//! Deterministic in-memory adapter for client and panel tests.

use std::collections::VecDeque;

use crate::client::{
    AdapterCapabilities, AdapterConfiguration, AdapterEvent, AdapterRequest, ClientAdapter,
};

#[derive(Debug)]
pub struct SimulatedAdapter {
    events: VecDeque<AdapterEvent>,
    requests: VecDeque<AdapterRequest>,
    request_capacity: usize,
}

impl Default for SimulatedAdapter {
    fn default() -> Self {
        Self::new(32)
    }
}

impl SimulatedAdapter {
    pub fn new(request_capacity: usize) -> Self {
        assert!(
            request_capacity > 0,
            "simulated request capacity must be non-zero"
        );
        Self {
            events: VecDeque::new(),
            requests: VecDeque::new(),
            request_capacity,
        }
    }

    pub fn push_event(&mut self, event: AdapterEvent) {
        // Preserve graph and request events as ordering barriers while
        // coalescing a same-source sample burst to its newest revision.
        if let AdapterEvent::Sample { generation, sample } = &event {
            for pending in self.events.iter_mut().rev() {
                let AdapterEvent::Sample {
                    generation: pending_generation,
                    sample: pending_sample,
                } = pending
                else {
                    break;
                };
                if pending_generation == generation
                    && pending_sample.source() == sample.source()
                    && pending_sample.kind() == sample.kind()
                {
                    if sample.sample_revision() > pending_sample.sample_revision() {
                        *pending = event;
                    }
                    return;
                }
            }
        }
        self.events.push_back(event);
    }

    pub fn take_request(&mut self) -> Option<AdapterRequest> {
        self.requests.pop_front()
    }

    pub fn request_count(&self) -> usize {
        self.requests.len()
    }
}

impl ClientAdapter for SimulatedAdapter {
    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            exact_port_observations: true,
            generic_property_writes: true,
            source_commands: true,
            live_update_rate: false,
        }
    }

    fn configure(&mut self, _configuration: AdapterConfiguration) -> Result<(), String> {
        Ok(())
    }

    fn poll(&mut self) -> Vec<AdapterEvent> {
        self.events.drain(..).collect()
    }

    fn submit(&mut self, request: AdapterRequest) -> Result<(), String> {
        if self.requests.len() == self.request_capacity {
            return Err("simulated adapter request capacity is full".into());
        }
        self.requests.push_back(request);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
