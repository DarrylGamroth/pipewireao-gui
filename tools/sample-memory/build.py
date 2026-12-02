#!/usr/bin/env python3
"""Build an instrumented native test executable without retaining source edits.

Usage: build.py WORKTREE baseline|candidate OUTPUT_BINARY
The caller supplies the same Cargo target and SDK environment for both builds.
"""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

worktree = Path(sys.argv[1]).resolve()
mode = sys.argv[2]
output = Path(sys.argv[3]).resolve()
source = worktree / "crates/native/src/pipewire_worker/sample_observation.rs"
harness = Path(__file__).with_name("harness.rs").read_text()
if mode == "baseline":
    shim = """
fn configure(_: &mut LatestSamples, _: usize, _: usize) {}
fn replenish(_: &Arc<SampleBufferPool>, _:usize) {}
fn pool_stats() -> serde_json::Value { serde_json::Value::Null }
fn prune_samples(_: &mut LatestSamples) -> bool { false }
fn idle_maintenance() {}
fn owner_maintenance() {}
fn retire_pools(_: &[Arc<SampleBufferPool>]) {}
fn make_pool(bytes:usize, _:usize) -> Result<Arc<SampleBufferPool>,String> {
    SampleBufferPool::with_buffer_count(bytes,MAX_SAMPLE_BYTE_COUNT,NDARRAY_SAMPLE_BUFFER_COUNT)
}
"""
elif mode == "candidate":
    shim = """
fn selection_mask(selectors:usize) -> u16 {
    use pipewireao_gui::client::NdArraySelection;
    let mut mask=NdArraySelection::default().mask_bit();
    if selectors>=1 { mask |= NdArraySelection {optical_classification:Some(O::Fringed),trigger_state:None}.mask_bit(); }
    if selectors>=2 { mask |= NdArraySelection {optical_classification:None,trigger_state:Some(T::Low)}.mask_bit(); }
    if selectors==9 {mask=511;}
    mask
}
fn configure(samples: &mut LatestSamples, sources: usize, selectors: usize) {
    samples.set_ndarray_interests((1..=sources as u32).map(|id|(id,selection_mask(selectors))).collect());
}
fn replenish(pool: &Arc<SampleBufferPool>,selectors:usize) {
    pool.maintain(selection_mask(selectors),false);
}
fn make_pool(bytes:usize,selectors:usize) -> Result<Arc<SampleBufferPool>,String> {
    let pool=SampleBufferPool::with_prepared_limit(bytes,MAX_SAMPLE_BYTE_COUNT)?;
    replenish(&pool,selectors);
    Ok(pool)
}
fn pool_stats() -> serde_json::Value {
    let s=super::pool::sample_memory_stats();
    serde_json::json!({"allocated_bytes":s.allocated_bytes,"in_use_bytes":s.in_use_bytes,
        "recycled_bytes":s.recycled_bytes,"high_water_bytes":s.high_water_bytes,
        "allocation_count":s.allocation_count})
}
fn prune_samples(samples: &mut LatestSamples) -> bool {
    samples.set_ndarray_interests(HashMap::new());
    true
}
fn idle_maintenance() { super::pool::trim_recycled_samples(); }
fn owner_maintenance() { super::pool::trim_recycled_samples(); }
fn retire_pools(pools: &[Arc<SampleBufferPool>]) { for pool in pools {pool.retire();} }
"""
else:
    raise ValueError("mode must be baseline or candidate")
metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--no-deps", "--format-version", "1"],
    cwd=worktree, text=True))
target = Path(metadata["target_directory"]).resolve()
repository = Path(__file__).resolve().parents[2]
if not any(target.is_relative_to(root / "target") for root in (repository, worktree)):
    raise SystemExit(f"Use a dedicated repository-local Cargo target, not {target}")
original = source.read_bytes()
with tempfile.TemporaryDirectory(prefix="sample-memory-build-") as temporary:
    fixture = Path(temporary) / "harness.rs"
    fixture.write_text(harness + shim)
    suffix = f'\n#[cfg(test)]\n#[path = {json.dumps(str(fixture))}]\nmod sample_memory_measurement;\n'.encode()
    injected = False
    try:
        # Shared targets can retain other-worktree absolute paths in dep-info.
        # A timestamp touch in this tree cannot invalidate that other path.
        # Remove only this workspace package's release artifacts, preserving
        # dependency builds and all debug validation output.
        subprocess.run(["cargo", "clean", "-p", "pipewireao-gui", "--release"],
                       cwd=worktree, check=True)
        source.write_bytes(original + suffix)
        injected = True
        result = subprocess.run(["cargo", "test", "-p", "pipewireao-gui-native", "--lib",
                                 "--release", "--no-run", "--message-format=json"],
                                cwd=worktree, stdout=subprocess.PIPE, text=True)
        if result.returncode:
            for line in result.stdout.splitlines():
                try:
                    message=json.loads(line)
                    if message.get("reason")=="compiler-message":
                        print(message["message"].get("rendered", ""),file=sys.stderr)
                except json.JSONDecodeError:
                    print(line,file=sys.stderr)
            raise SystemExit(result.returncode)
        artifacts = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
        binary = next(a["executable"] for a in artifacts if a.get("reason")=="compiler-artifact"
                      and a.get("executable") and a["target"]["name"]=="pipewireao_gui_native")
        shutil.copy2(binary, output)
        print(output)
    finally:
        if injected:
            current = source.read_bytes()
            if current.count(suffix) != 1:
                raise RuntimeError("test-module injection changed during build; inspect source manually")
            source.write_bytes(current.replace(suffix, b"", 1))
