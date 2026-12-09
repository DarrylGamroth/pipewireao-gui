module TestGraphSupport

using PipeWireAO

export FixtureConnection,
    TestGraphError,
    assert_names_available,
    close_fixture_connection,
    configure_environment!,
    create_link,
    created_source_node,
    default_runtime_directory,
    ensure_files,
    enum_port_params,
    global_node_id,
    named_nodes,
    node_output_port,
    open_fixture_connection,
    run_while_nodes_present,
    wait_for_named_node,
    workspace_root

const REMOTE = "pipewire-ao-0"
const NODE_INTERFACE = "PipeWire:Interface:Node"
const PORT_INTERFACE = "PipeWire:Interface:Port"

"A local development graph could not be constructed or maintained."
struct TestGraphError <: Exception
    message::String
end

Base.showerror(io::IO, error::TestGraphError) = print(io, error.message)

workspace_root() = normpath(joinpath(@__DIR__, "..", ".."))

function default_runtime_directory()
    haskey(ENV, "PIPEWIREAO_RUNTIME_DIR") && return ENV["PIPEWIREAO_RUNTIME_DIR"]
    haskey(ENV, "XDG_RUNTIME_DIR") && return ENV["XDG_RUNTIME_DIR"]
    uid = ccall(:getuid, Cuint, ())
    return "/run/user/$uid"
end

function configure_environment!(
    pipewire_build::AbstractString,
    plugin_build::AbstractString,
    runtime_directory::AbstractString;
    remote::AbstractString=REMOTE,
    module_build::AbstractString=plugin_build,
)
    ENV["PIPEWIREAO_CONFIG_DIR"] = joinpath(pipewire_build, "src", "daemon")
    ENV["PIPEWIREAO_SPA_PLUGIN_DIR"] = join(
        (
            joinpath(plugin_build, "spa", "plugins"),
            joinpath(pipewire_build, "spa", "plugins"),
        ),
        ':',
    )
    ENV["PIPEWIREAO_MODULE_DIR"] = join(
        (
            joinpath(module_build, "src", "modules", "queue"),
            joinpath(pipewire_build, "src", "modules"),
        ),
        ':',
    )
    ENV["PIPEWIREAO_RUNTIME_DIR"] = runtime_directory
    ENV["PIPEWIREAO_REMOTE"] = remote
    ENV["PIPEWIREAO_LOG_SYSTEMD"] = "false"
    return nothing
end

function ensure_files(paths)
    missing = sort!(String[String(path) for path in paths if !isfile(path)])
    isempty(missing) || throw(
        TestGraphError("missing build artifacts: " * join(missing, ", ")),
    )
    return nothing
end

mutable struct CoreErrorState
    value::Union{Nothing,PipeWireError}
end

struct CoreErrorRecorder
    state::CoreErrorState
end

function (recorder::CoreErrorRecorder)(
    ::CoreConnection,
    ::UInt32,
    ::Cint,
    error::PipeWireError,
)
    recorder.state.value = error
    return nothing
end

"An owning connection used only by the local development fixtures."
struct FixtureConnection{LoopType,ContextType,CoreType,RegistryType}
    loop::LoopType
    context::ContextType
    core::CoreType
    registry::RegistryType
    core_error::CoreErrorState
end

function open_fixture_connection(; remote::AbstractString=REMOTE)
    loop = MainLoop()
    context = nothing
    core = nothing
    registry = nothing
    try
        context = Context(loop)
        core_error = CoreErrorState(nothing)
        core = CoreConnection(
            context;
            properties=Dict(
                "application.name" => "PipeWireAO GUI development fixture",
                "remote.name" => String(remote),
            ),
            on_error=CoreErrorRecorder(core_error),
        )
        registry = Registry(core)
        connection = FixtureConnection(loop, context, core, registry, core_error)
        roundtrip(registry)
        return connection
    catch error
        registry === nothing || close(registry)
        core === nothing || close(core)
        context === nothing || close(context)
        close(loop)
        if error isa PipeWireError
            detail = sprint(showerror, error)
            throw(TestGraphError("could not connect to PipeWire remote $remote: $detail"))
        end
        rethrow()
    end
end

function close_fixture_connection(connection::FixtureConnection)
    close(connection.registry)
    close(connection.core)
    close(connection.context)
    close(connection.loop)
    return nothing
end

function named_nodes(global_objects::AbstractVector{Global})
    result = Dict{String,Vector{UInt32}}()
    for global_object in global_objects
        global_object.type == NODE_INTERFACE || continue
        name = get(global_object.properties, "node.name", nothing)
        name === nothing && continue
        push!(get!(result, name, UInt32[]), global_object.id)
    end
    return result
end

named_nodes(registry::Registry) = named_nodes(globals(registry))

function created_source_node(global_objects::AbstractVector{Global}, source_id::UInt32)
    matches = filter(object -> object.id == source_id, global_objects)
    length(matches) == 1 || throw(
        TestGraphError("created source global $source_id is missing or ambiguous"),
    )
    node = only(matches)
    node.type == NODE_INTERFACE || throw(
        TestGraphError("created source global $source_id is not a Node"),
    )
    name = get(node.properties, "node.name", "")
    isempty(name) && throw(TestGraphError("created source global $source_id has no node.name"))
    return node
end

function assert_names_available(registry::Registry, names)
    present = named_nodes(registry)
    collisions = sort!(String[name for name in names if haskey(present, name)])
    isempty(collisions) || throw(
        TestGraphError(
            "test-graph node names are already in use: " * join(collisions, ", "),
        ),
    )
    return nothing
end

function wait_for_named_node(
    connection::FixtureConnection,
    name::AbstractString;
    timeout::Real=8,
)
    timeout > 0 || throw(ArgumentError("node wait timeout must be positive"))
    deadline = time_ns() + round(UInt64, timeout * 1_000_000_000)
    while true
        roundtrip(connection.registry)
        matches = get(named_nodes(connection.registry), String(name), UInt32[])
        length(matches) == 1 && return only(matches)
        length(matches) > 1 && throw(
            TestGraphError("node name $name is ambiguous: IDs $(join(matches, ", "))"),
        )
        time_ns() >= deadline && throw(
            TestGraphError("timed out waiting for node $name"),
        )
        sleep(0.05)
    end
end

function global_node_id(global_object::Global)
    global_object.type == PORT_INTERFACE || return nothing
    value = get(global_object.properties, "node.id", nothing)
    value === nothing && return nothing
    return tryparse(UInt32, value)
end

function node_output_port(registry::Registry, node_id::Integer)
    object_id = UInt32(node_id)
    matches = Global[]
    for global_object in globals(registry)
        global_object.type == PORT_INTERFACE || continue
        global_node_id(global_object) == object_id || continue
        get(global_object.properties, "port.direction", nothing) == "out" || continue
        push!(matches, global_object)
    end
    length(matches) == 1 || throw(
        TestGraphError(
            "video source node $node_id must expose exactly one output port; " *
            "found $(length(matches))",
        ),
    )
    return only(matches)
end

function enum_port_params(
    connection::FixtureConnection,
    port_global::Global,
    parameter_id::Integer,
)
    parameters = Pod[]
    port = bind(
        connection.registry,
        port_global,
        Port;
        on_param=(port, sequence, id, index, next, parameter) -> begin
            id == UInt32(parameter_id) || return nothing
            parameter === nothing || push!(parameters, parameter)
            return nothing
        end,
    )
    try
        enum_params!(port, parameter_id)
        roundtrip(port)
    finally
        close(port)
    end
    return parameters
end

function create_link(
    connection::FixtureConnection,
    output_node::Integer,
    input_node::Integer;
    output_port::Integer=0,
    input_port::Integer=0,
)
    link = create_object(
        connection.core,
        "link-factory",
        Link;
        properties=Dict(
            "link.output.node" => string(output_node),
            "link.output.port" => string(output_port),
            "link.input.node" => string(input_node),
            "link.input.port" => string(input_port),
        ),
    )
    roundtrip(link)
    return link
end

struct RequiredNodeMonitor{RegistryType,LoopType}
    registry::RegistryType
    loop::LoopType
    required_nodes::Set{String}
    problem::Base.RefValue{Union{Nothing,String}}
end

function (monitor::RequiredNodeMonitor)(::TimerSource, ::UInt64)
    available = Set(keys(named_nodes(monitor.registry)))
    missing = sort!(collect(setdiff(monitor.required_nodes, available)))
    if !isempty(missing)
        monitor.problem[] = "required test-graph nodes disappeared: " * join(missing, ", ")
        quit!(monitor.loop)
    end
    return nothing
end

function run_while_nodes_present(connection::FixtureConnection, required_nodes)
    problem = Ref{Union{Nothing,String}}(nothing)
    monitor = RequiredNodeMonitor(
        connection.registry,
        connection.loop,
        Set{String}(String(name) for name in required_nodes),
        problem,
    )
    timer = TimerSource(connection.loop, monitor; delay=1, interval=1)
    try
        run!(connection.loop)
    finally
        close(timer)
    end
    problem[] === nothing || throw(TestGraphError(something(problem[])))
    connection.core_error.value === nothing || throw(
        TestGraphError(
            "PipeWire connection failed: " * sprint(showerror, connection.core_error.value),
        ),
    )
    return nothing
end

end
