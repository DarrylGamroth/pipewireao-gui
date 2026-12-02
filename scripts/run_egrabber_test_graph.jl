#!/usr/bin/env julia
"""Run one eGrabber Video/Source through a capacity-one observation queue."""

include("test_graph_support.jl")

using PipeWireAO
using .TestGraphSupport

const SOURCE_FACTORY = "api.egrabber.source"
const SOURCE_NODE = "video-source"
const QUEUE_INPUT_NODE = "video-queue-input"
const VIDEO_NODE = "video-queue-output"
const VIDEO_SAMPLE = "raw-video-frame"

Base.@kwdef mutable struct Options
    pipewire_build::String = joinpath(workspace_root(), "PipeWireAO", "build")
    plugin_build::String = joinpath(
        workspace_root(),
        "pipewireao-spa-plugin-egrabber",
        "build",
    )
    queue_build::String = joinpath(workspace_root(), "pipewireao-spa-plugins-core", "build")
    runtime_directory::String = default_runtime_directory()
    producer::String = "gigelink"
    serial::Union{Nothing,String} = nothing
    user_id::Union{Nothing,String} = nothing
    camera_serial::Union{Nothing,String} = nothing
    interface_index::Int = 0
    device_index::Int = 0
    stream_index::Int = 0
    control::String = "auto"
    buffer_count::Int = 8
    help::Bool = false
end

function usage(io::IO=stdout)
    println(
        io,
        "Usage: julia --startup-file=no --project=scripts " *
        "scripts/run_egrabber_test_graph.jl [options]",
    )
    println(io, "  --pipewire-build PATH     Local PipeWireAO build directory")
    println(io, "  --plugin-build PATH       Local device-plugin build directory")
    println(io, "  --queue-build PATH        Local core-plugin build directory")
    println(io, "  --runtime-directory PATH  PipeWireAO runtime directory")
    println(io, "  --producer NAME           eGrabber producer (default: gigelink)")
    println(io, "  --serial VALUE            Select a discovered device serial")
    println(io, "  --user-id VALUE           Select a GenICam user ID")
    println(io, "  --camera-serial VALUE     Select a CLProtocol camera serial")
    println(io, "  --interface-index INDEX   Fallback GenTL interface index (default: 0)")
    println(io, "  --device-index INDEX      Fallback GenTL device index (default: 0)")
    println(io, "  --stream-index INDEX      GenTL stream index (default: 0)")
    println(io, "  --control MODE            auto, remote, clprotocol, or none")
    println(io, "  --buffer-count COUNT      eGrabber buffers (minimum: 2)")
    return nothing
end

function option_value(arguments, index, option)
    index < length(arguments) || throw(TestGraphError("$option requires a value"))
    return arguments[index + 1]
end

function parse_index(value, option)
    index = try
        parse(Int, value)
    catch
        throw(TestGraphError("$option must be a nonnegative integer"))
    end
    0 <= index <= typemax(Cint) || throw(
        TestGraphError("$option must be between 0 and $(typemax(Cint))"),
    )
    return index
end

function parse_arguments(arguments=ARGS)
    options = Options()
    index = 1
    while index <= length(arguments)
        argument = arguments[index]
        if argument in ("-h", "--help")
            options.help = true
            index += 1
            continue
        end
        value = option_value(arguments, index, argument)
        if argument == "--pipewire-build"
            options.pipewire_build = value
        elseif argument == "--plugin-build"
            options.plugin_build = value
        elseif argument == "--queue-build"
            options.queue_build = value
        elseif argument == "--runtime-directory"
            options.runtime_directory = value
        elseif argument == "--producer"
            options.producer = value
        elseif argument == "--serial"
            options.serial = value
        elseif argument == "--user-id"
            options.user_id = value
        elseif argument == "--camera-serial"
            options.camera_serial = value
        elseif argument == "--interface-index"
            options.interface_index = parse_index(value, argument)
        elseif argument == "--device-index"
            options.device_index = parse_index(value, argument)
        elseif argument == "--stream-index"
            options.stream_index = parse_index(value, argument)
        elseif argument == "--control"
            options.control = value
        elseif argument == "--buffer-count"
            options.buffer_count = try
                parse(Int, value)
            catch
                throw(TestGraphError("--buffer-count must be an integer"))
            end
        else
            throw(TestGraphError("unknown option: $argument"))
        end
        index += 2
    end
    options.control in ("auto", "remote", "clprotocol", "none") || throw(
        TestGraphError("--control must be auto, remote, clprotocol, or none"),
    )
    options.buffer_count >= 2 || throw(
        TestGraphError("--buffer-count must be at least 2"),
    )
    return options
end

function source_properties(options::Options)
    properties = Dict(
        "factory.name" => SOURCE_FACTORY,
        "node.name" => SOURCE_NODE,
        "media.name" => VIDEO_SAMPLE,
        "node.loop.name" => "rtc",
        "api.egrabber.producer" => options.producer,
        "api.egrabber.interface-index" => string(options.interface_index),
        "api.egrabber.device-index" => string(options.device_index),
        "api.egrabber.stream-index" => string(options.stream_index),
        "api.egrabber.output-mode" => "frame",
        "api.egrabber.control" => options.control,
        "api.egrabber.buffer-count" => string(options.buffer_count),
    )
    for (key, value) in (
        "api.egrabber.serial" => options.serial,
        "api.egrabber.user-id" => options.user_id,
        "api.egrabber.camera-serial" => options.camera_serial,
    )
        value === nothing || (properties[key] = value)
    end
    return properties
end

function queue_module_arguments()
    return "queue.max-buffers=1 " *
           "queue.overflow=drop-oldest " *
           "queue.storage=lease " *
           "queue.media=video/raw " *
           "capture.props={ node.name=$QUEUE_INPUT_NODE media.name=$VIDEO_SAMPLE " *
           "media.class=Video/Sink } " *
           "playback.props={ node.name=$VIDEO_NODE media.class=Video/Source " *
           "media.name=$VIDEO_SAMPLE device.api=pipewireao.queue }"
end

function created_source_node(global_objects::AbstractVector{Global}, source_id::UInt32)
    matches = filter(object -> object.id == source_id, global_objects)
    length(matches) == 1 || throw(
        TestGraphError("created source global $source_id is missing or ambiguous"),
    )
    node = only(matches)
    node.type == TestGraphSupport.NODE_INTERFACE || throw(
        TestGraphError("created source global $source_id is not a Node"),
    )
    name = get(node.properties, "node.name", "")
    isempty(name) && throw(TestGraphError("created source global $source_id has no node.name"))
    return node
end

function main(arguments=ARGS)
    options = parse_arguments(arguments)
    if options.help
        usage()
        return nothing
    end

    pipewire_build = abspath(options.pipewire_build)
    plugin_build = abspath(options.plugin_build)
    queue_build = abspath(options.queue_build)
    runtime_directory = abspath(options.runtime_directory)
    ensure_files(
        (
            joinpath(plugin_build, "spa", "plugins", "egrabber", "libspa-egrabber.so"),
            joinpath(
                queue_build,
                "src",
                "modules",
                "queue",
                "libpipewire-module-queue.so",
            ),
        ),
    )
    configure_environment!(
        pipewire_build,
        plugin_build,
        runtime_directory;
        module_build=queue_build,
    )

    connection = open_fixture_connection()
    source = nothing
    queue = nothing
    link = nothing
    try
        assert_names_available(
            connection.registry,
            (QUEUE_INPUT_NODE, VIDEO_NODE),
        )
        source = create_object(
            connection.core,
            "spa-node-factory",
            Node;
            properties=source_properties(options),
        )
        roundtrip(source)
        source_id = bound_id(source)
        roundtrip(connection.registry)
        source_node = created_source_node(globals(connection.registry), source_id)
        source_name = source_node.properties["node.name"]

        queue = load_module(
            connection.context,
            "libpipewire-module-queue";
            arguments=queue_module_arguments(),
        )
        queue_input_id = wait_for_named_node(connection, QUEUE_INPUT_NODE)
        video_id = wait_for_named_node(connection, VIDEO_NODE)
        link = create_link(connection, source_id, queue_input_id)

        println(
            "Ready: $source_name (node $source_id) -> capacity-one queue -> " *
            "$VIDEO_NODE (node $video_id) on $(TestGraphSupport.REMOTE)",
        )
        println(
            "Open pipewireao-gui with config/egrabber-video-source.yaml; " *
            "press Ctrl-C here to stop.",
        )
        run_while_nodes_present(connection, (source_name, QUEUE_INPUT_NODE, VIDEO_NODE))
    finally
        link === nothing || close(link)
        queue === nothing || close(queue)
        source === nothing || close(source)
        close_fixture_connection(connection)
    end
    return nothing
end

if abspath(PROGRAM_FILE) == @__FILE__
    try
        main()
    catch error
        if error isa InterruptException
            exit(0)
        elseif error isa TestGraphError
            println(stderr, "test graph failed: ", error)
            exit(1)
        end
        rethrow()
    end
end
