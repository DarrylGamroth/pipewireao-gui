# Run with the pinned RTC project and its scripted graph transport.
using Test, SHA
using PipeWireAO
using PipeWireAORTC
import Clocks

include(joinpath(dirname(Base.active_project()), "test", "media_session_controls.jl"))
const Controls = MediaSessionControlsTests
const SPA = PipeWireAO.SPA
const PREFIX = Controls.RECOVERY_PREFIX
const CONTROL = Controls.CORRECTION_PREFIX
const NOW = Int64(1_000_000_000)

function rust_command(case)
    bytes = read(joinpath(only(ARGS), case))
    header, payload = PipeWireAORTC.ControlCodec.decode_request(bytes)
    command = PipeWireAORTC.MediaSession.Ingress._command(header, payload)
    @test header.operation == 13
    @test PipeWireAORTC.SessionCodec.encode_request(header, command).data == bytes
    return command
end

# State is independent of the request. The two controllers adopt generations
# 6 and 4 before release. Closing loop1 advances only its generation to 7.
function admission(case; coupled = false, staged = false, guarded = true, changes = Dict())
    command = rust_command(case)
    target = case == "second" ? "loop2" : "loop1"
    key = target * ":closed"
    config = Dict(
        "node.pids" => Dict("g" => 19),
        "owners" => [
            Dict(
                "pid" => 19,
                "bootstrap-node" => "bootstrap",
                "bootstrap-instance" => "17",
            ),
        ],
    )
    p = PREFIX
    values = Dict(
        CONTROL * "version" => Pod(Int32(1)),
        CONTROL * "owner-instance" => Pod(Int64(17)),
        "pipewireao.run-control.actual-state" => Pod("running"),
        p * "version" => Pod(Int32(coupled ? 2 : 1)),
        p * "state" => Pod("released"),
        p * "closure-inhibited" => Pod(false),
        p * "request-token" => Pod(Int64(7)),
        p * "recovery-generation" => Pod(Int64(3)),
        p * "release-token" => Pod(Int64(3)),
        p * "requested-generation" => Pod(Int64(5)),
        p * "active-generation" => Pod(Int64(5)),
        p * "reference-reached" => Pod(!staged),
        p * "reference-timeout-ms" => Pod(Int32(100)),
        p * "observation-sequence" => Pod(Int64(42)),
        p * "observation-monotonic-nanoseconds" => Pod(NOW),
    )
    if coupled
        values[p*"controller-count"] = Pod(Int32(2))
    else
        values[p*"controller"] = Pod("loop1")
        values[p*"close-guarded"] = Pod(guarded)
    end
    for index in 1:(coupled ? 2 : 1)
        name = "loop$index"
        closed = index == 1 && (staged || case == "open")
        generation = index == 2 ? 4 : (staged ? 7 : 6)
        if coupled
            field = p * "controller-$index"
            values[field] = Pod(name)
            values[field*"-close-guarded"] = Pod(!closed)
            values[field*"-ready"] = Pod(name == target)
            values[field*"-observation-sequence"] = Pod(Int64(43))
            values[field*"-observation-monotonic-nanoseconds"] = Pod(NOW)
        end
        values[name*":closed"] = Pod(closed)
        values[name*":requested-generation"] = Pod(Int64(generation))
        values[name*":active-generation"] = Pod(Int64(generation))
        field = CONTROL * name * ":closed."
        values[field*"state"] = Pod(closed ? "Closed" : "Open")
        values[field*"requested"] = Pod(closed)
        values[field*"fault"] = Pod("")
    end
    merge!(values, changes)
    next = Controls.policy_long(values[target*":active-generation"]) + 1
    after = Dict(
        target * ":requested-generation" => Pod(next),
        target * ":active-generation" => Pod(next),
        key => Pod(case != "open"),
    )
    info = Pod(PipeWireAO.prop_info_param(SPA.PropInfo(key, Pod(false))))
    props(fields) = Pod(PipeWireAO.props_param(SPA.Props(collect(fields))))
    runtime = Controls.Runtime(
        [[info], [props(values)], [props(after)]];
        configuration = config,
        clock = Clocks.CachedNanoClock(NOW),
    )
    runtime.graphs["g"] = UInt64(1)
    runtime.groups["loop"] = Controls.Group(["g"], String[], true)
    return runtime, command, key
end

function check_write(case; kwargs...)
    runtime, command, key = admission(case; kwargs...)
    Controls.update_properties!(runtime, Controls.job(runtime), command)
    @test runtime.mutations == 1
    submitted = Controls.named_values(only(runtime.submitted))
    @test only(keys(submitted)) == key
    @test Controls.policy_bool(submitted[key]) == (case != "open")
end

function check_refusal(case, reason; kwargs...)
    runtime, command, _ = admission(case; kwargs...)
    @test_throws reason Controls.update_properties!(runtime, Controls.job(runtime), command)
    @test runtime.mutations == 0
    @test isempty(runtime.submitted)
end

@testset "Rust operation 13 through RTC admission" begin
    # Check the whole adapter output against RTC's existing Julia golden case.
    index = joinpath(
        dirname(Base.active_project()), "test", "data", "native-session-v1", "index.tsv"
    )
    row = only(filter(line -> startswith(line, "guarded-close\t"), readlines(index)))
    @test bytes2hex(sha256(read(joinpath(only(ARGS), "guarded")))) == last(split(row, '\t'))
    check_write("guarded")
    check_write("plain"; guarded = false)
    check_write("open"; guarded = false)
    check_refusal("plain", "requires expected generations")
    check_refusal("guarded", "requires one guarded controller"; guarded = false)
    check_refusal(
        "guarded",
        "owner incarnation changed";
        changes = Dict(CONTROL * "owner-instance" => Pod(Int64(99))),
    )
    for field in (
        PREFIX * "request-token",
        PREFIX * "recovery-generation",
        PREFIX * "release-token",
        PREFIX * "requested-generation",
        PREFIX * "active-generation",
    )
        check_refusal(
            "guarded", "owner or release changed"; changes = Dict(field => Pod(Int64(99)))
        )
    end
    check_write("first"; coupled = true)
    check_write("second"; coupled = true, staged = true)
    check_refusal("guarded", "controller scope changed"; coupled = true)
    check_refusal("reordered", "identity or generation changed"; coupled = true)
    for name in ("loop1", "loop2")
        changes = Dict(
            name * ":requested-generation" => Pod(Int64(8)),
            name * ":active-generation" => Pod(Int64(8)),
        )
        check_refusal("first", "identity or generation changed"; coupled = true, changes)
        check_refusal(
            "first",
            "adoption is pending";
            coupled = true,
            changes = Dict(name * ":active-generation" => Pod(Int64(8))),
        )
    end
    check_refusal(
        "second",
        "identity or generation changed";
        coupled = true,
        staged = true,
        changes = Dict("loop1:requested-generation" => Pod(Int64(8))),
    )
    check_refusal(
        "first",
        "reference is not confirmed";
        coupled = true,
        changes = Dict(PREFIX * "controller-1-ready" => Pod(false)),
    )
end
