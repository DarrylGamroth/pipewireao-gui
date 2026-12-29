# Publish the public RTC's read-only Status endpoint on a test-owned core.
using PipeWireAORTC

function with_fixture_session(f, remote, core_pid, config_path, uuid)
    node = "pipewireao.rtc.session.gui-coverage"
    policy = Dict(
        "instance" => "101",
        "controller.instance" => "102",
        "admission.controller-instance" => "103",
        "node.name" => node,
        "controller.node.name" => "pipewireao.rtc.controller.gui-coverage",
        "startup.timeout-ms" => 300_000,
        "session.uuid" => uuid,
        "properties" => Dict("pipewireao.rtc.session.session-uuid" => uuid),
        "core.owner" => Dict("pid" => parse(Int, core_pid), "nodes" => String[]),
        "owners" => [],
        "node.pids" => Dict{String,Int}(),
        "source" =>
            Dict("role" => "fixture", "control-node" => "unused-source", "pid" => getpid()),
        # There is no processing graph. The session can answer Status while the
        # deliberately absent source prevents it from starting acquisition.
        "session" => Dict(
            "sources" => [],
            "graphs" => [],
            "sinks" => [],
            "links" => [
                Dict("output" => "unused-source:output", "input" => "unused-sink:input"),
            ],
        ),
    )
    config = Dict(
        "context.properties" => Dict(
            "remote.name" => remote,
            "library.use-fallback" => false,
            "support.dbus" => false,
        ),
        "context.modules" => [
            Dict("name" => name) for name in
            ("libpipewire-module-protocol-native", "libpipewire-module-client-node")
        ],
        "pipewireao.session" => policy,
    )
    PipeWireAORTC.ScienceExport.write_spa_config(config_path, config)
    session = PipeWireAORTC.MediaSession.Session(config_path)
    discovery = PipeWireAORTC.SessionDiscovery
    directory = discovery.registry_directory()
    record = discovery.SessionRecord(
        "gui-coverage", uuid, UInt32(getpid()), Int64(101), remote, node
    )
    try
        for _ in 1:100
            PipeWireAORTC.MediaSession.Agent.do_work(session)
            sleep(0.001)
        end
        discovery.publish!(directory, record)
        f(session, record)
    finally
        discovery.remove!(directory, record)
        close(session)
    end
end

if abspath(PROGRAM_FILE) == @__FILE__
    with_fixture_session(ARGS...) do session, _
        println("RTC ready")
        flush(stdout)
        PipeWireAORTC.MediaSession.serve!(session)
    end
end
