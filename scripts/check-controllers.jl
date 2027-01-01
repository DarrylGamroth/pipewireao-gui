# Exercise the RTC admission gate and transports. An unconfigured graph
# cannot produce success, so only successful graph results use fixture data.
using PipeWireAO, PipeWireAORTC
import Clocks
include(joinpath(@__DIR__, "..", "tools", "module-review", "fixture", "rtc.jl"))
include(joinpath(dirname(Base.active_project()), "test", "native_session_fixtures.jl"))

const Media = PipeWireAORTC.MediaSession
const Gate = Media.Ingress
const Codec = PipeWireAORTC.ControlCodec
const Client = PipeWireAORTC.ControlClient
deadline() = Clocks.time_nanos(Clocks.SystemNanoClock()) + 45_000_000_000

# Stop at the next incoming request so the test can order the two controllers'
# deliveries without relying on sleeps or guessing when Status is pending.
function next_request(session, task, rust)
    until = deadline()
    while true
        process_exited(rust) && error("GUI test exited before submitting Status")
        if istaskdone(task)
            fetch(task)
            error("peer request resolved before dispatch")
        end
        Clocks.time_nanos(session.source_clock) < until || error("no native request")
        Clocks.update!(session.clock, Clocks.time_nanos(session.source_clock))
        PipeWireAO.iterate!(session.loop; max_dispatches = 1)
        while (event = Media.next_event!(session.queue)) !== nothing
            event isa Media.RequestReceived && return event
            Media.update!(session, event)
            Media.observe_controllers!(session)
            Media.drain!(session)
        end
        sleep(0.001)
    end
end

function pump_until(ready, session)
    until = deadline()
    while !ready()
        Clocks.time_nanos(session.source_clock) < until || error("fixture deadline")
        Media.Agent.do_work(session)
        sleep(0.001)
    end
end

function update!(session, peer, rust, command, bytes; overlap)
    # If the GUI exits early, cancel and join before closing the native peer.
    cancelled = Ref(false)
    check() = cancelled[] && error("fixture stopped")
    task = @async Client.request!(peer, command; deadline = deadline(), check)
    try
        deliver!(session, peer.identity, rust, task, bytes; overlap)
    finally
        cancelled[] = true
        wait(task; throw = false)
    end
end

function deliver!(session, identity, rust, task, bytes; overlap)
    event = next_request(session, task, rust)
    Media.update!(session, event)
    gate = session.ingress
    action = only(Gate.take_actions!(gate))
    ticket = action.ticket
    h = ticket.header
    reference, payload = Codec.decode_completion(bytes)
    @assert h.operation == reference.operation && h.controller == identity
    header = Codec.ReplyHeader(
        h.controller, h.endpoint_instance, h.token, h.operation, reference.result
    )
    if overlap
        # Advertise the accepted token. Keep the old completion retained for
        # a new controller attaching while this update is still outstanding.
        Gate.state!(gate, gate.lifecycle)
        Media.drain!(session)
        status = next_request(session, task, rust)
        request, _ = Codec.decode_request(status.pod)
        @assert request.operation == 3 && request.token == h.token + 1
        @assert request.controller != h.controller
        Gate.state!(gate, gate.lifecycle)
        Media.drain!(session)
    end
    if reference.result < 0
        # Real negative completions come from the Configuring session.
        Media.apply!(session, action)
    else
        completion = Codec.encode_completion(header, payload; endpoint = :lifecycle)
        Gate.complete!(gate, ticket, completion)
    end
    Media.drain!(session)
    pump_until(() -> istaskdone(task), session)
    @assert fetch(task).header == header
    if overlap
        Media.update!(session, status)
        Media.drain!(session)
    end
end

function check_controllers(session, record)
    cases = Dict(c.name => c.bytes for c in NativeSessionFixtures.cases())
    connected = @async Client.connect(
        PipeWireAORTC.SessionProfile.Profile(),
        record.remote,
        record.node_name,
        record.owner_pid,
        record.incarnation;
        deadline = deadline(),
    )
    pump_until(() -> istaskdone(connected), session)
    peer = fetch(connected)
    try
        rust = run(
            pipeline(
                `cargo test --locked -p pipewireao-gui-native --lib live_multi_controller_selection -- --ignored --nocapture`;
                stdout,
                stderr,
            );
            wait = false,
        )
        try
            for op in (14, 17, 18, 19), result in (0, -5)
                marker = joinpath(ENV["GUI_CONTROLLER_FIXTURE"], "start-$op-$result")
                pump_until(session) do
                    process_exited(rust) && error("GUI test exited early")
                    isfile(marker)
                end
                _, command = PipeWireAORTC.RunnerCodec.decode_request(
                    cases[op == 17 ? "inline" : "request-$op"]
                )
                bytes = cases[result == 0 ? "foreign-$op" : "foreign-error-$op"]
                update!(session, peer, rust, command, bytes; overlap = false)
                update!(session, peer, rust, command, bytes; overlap = true)
            end
            pump_until(() -> process_exited(rust), session)
            @assert success(rust)
        finally
            process_running(rust) && kill(rust)
            wait(rust)
        end
    finally
        close(peer)
    end
end

with_fixture_session(check_controllers, ARGS...)
