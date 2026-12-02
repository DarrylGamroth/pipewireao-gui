#!/usr/bin/env julia
"""Run one Iris Video/Source through a capacity-one observation queue."""

include("test_graph_support.jl")

using PipeWireAO
using .TestGraphSupport

const SOURCE_FACTORY = "api.iris.source"
const SOURCE_NODE = "iris-video-source"
const QUEUE_INPUT_NODE = "video-queue-input"
const VIDEO_NODE = "video-queue-output"
const VIDEO_SAMPLE = "raw-video-frame"

Base.@kwdef mutable struct Options
    remote::String = ""
    producer::String = ""
    serial::Union{Nothing,String} = nothing
    interface_id::Union{Nothing,String} = nothing
    device_id::Union{Nothing,String} = nothing
    stream_index::UInt32 = 0
    acquisition_control::String = "remote-and-stream"
    buffer_count::Union{Nothing,UInt32} = nothing
end

function usage(io::IO=stdout)
    print(io, """
    Usage: julia --startup-file=no --project=scripts scripts/run_iris_test_graph.jl
           --remote /path/to/test/socket --producer /path/to/producer.cti [options]

      --serial VALUE             Select a device by serial number
      --interface-id ID          Select a GenTL interface, paired with a device ID or serial
      --device-id ID             Select a device by exact ID, paired with an interface ID
      --stream-index INDEX       Zero-based stream index (default: 0)
      --acquisition-control MODE remote-and-stream (default) or stream-only
      --buffer-count COUNT       Exact acquisition buffer count (default: producer minimum or higher)
    """)
    return nothing
end

function parse_count(value, option)
    count = tryparse(UInt32, value)
    count === nothing && throw(TestGraphError("$option requires an unsigned 32-bit integer"))
    return count
end

function parse_arguments(arguments=ARGS)
    options = Options()
    index = 1
    while index <= length(arguments)
        option = arguments[index]
        index < length(arguments) || throw(TestGraphError("$option requires a value"))
        value = arguments[index + 1]
        (isempty(strip(value)) || startswith(value, "--")) &&
            throw(TestGraphError("$option requires a value"))
        if option == "--remote"
            options.remote = value
        elseif option == "--producer"
            options.producer = value
        elseif option == "--serial"
            options.serial = value
        elseif option == "--interface-id"
            options.interface_id = value
        elseif option == "--device-id"
            options.device_id = value
        elseif option == "--stream-index"
            options.stream_index = parse_count(value, option)
        elseif option == "--acquisition-control"
            options.acquisition_control = value
        elseif option == "--buffer-count"
            options.buffer_count = parse_count(value, option)
            iszero(options.buffer_count) &&
                throw(TestGraphError("--buffer-count must be positive"))
        else
            throw(TestGraphError("unknown option: $option"))
        end
        index += 2
    end
    isabspath(options.remote) ||
        throw(TestGraphError("--remote requires an absolute path to the test daemon socket"))
    isempty(options.producer) && throw(TestGraphError("--producer requires a GenTL CTI"))
    if options.device_id !== nothing
        options.interface_id !== nothing && options.serial === nothing ||
            throw(TestGraphError("--device-id requires --interface-id and excludes --serial"))
    elseif options.interface_id !== nothing && options.serial === nothing
        throw(TestGraphError("--interface-id requires --device-id or --serial"))
    end
    options.acquisition_control in ("remote-and-stream", "stream-only") ||
        throw(TestGraphError("--acquisition-control must be remote-and-stream or stream-only"))
    return options
end

function source_properties(options::Options)
    properties = Dict(
        "factory.name" => SOURCE_FACTORY,
        "node.name" => SOURCE_NODE,
        "media.name" => VIDEO_SAMPLE,
        "node.loop.name" => "iris",
        "api.iris.producer" => options.producer,
        "api.iris.stream-index" => string(options.stream_index),
        "api.iris.acquisition-control" => options.acquisition_control,
    )
    for (key, value) in (
        "api.iris.serial-number" => options.serial,
        "api.iris.interface-id" => options.interface_id,
        "api.iris.device-id" => options.device_id,
        "api.iris.buffer-count" => options.buffer_count,
    )
        value === nothing || (properties[key] = string(value))
    end
    return properties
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
    if arguments == ["--help"] || arguments == ["-h"]
        usage()
        return nothing
    end
    options = parse_arguments(arguments)
    connection = open_fixture_connection(; remote=options.remote)
    source = nothing
    link = nothing
    try
        assert_names_available(connection.registry, (SOURCE_NODE,))
        queue_input_id = wait_for_named_node(connection, QUEUE_INPUT_NODE)
        video_id = wait_for_named_node(connection, VIDEO_NODE)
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

        link = create_link(connection, source_id, queue_input_id)

        println(
            "Ready: $source_name (node $source_id) -> capacity-one queue -> " *
            "$VIDEO_NODE (node $video_id) on $(options.remote)",
        )
        println(
            "Open pipewireao-gui with config/iris-video-source.yaml. " *
            "Press Ctrl-C here to stop.",
        )
        flush(stdout)
        run_while_nodes_present(connection, (source_name, QUEUE_INPUT_NODE, VIDEO_NODE))
    finally
        link === nothing || close(link)
        source === nothing || close(source)
        close_fixture_connection(connection)
    end
    return nothing
end

if abspath(PROGRAM_FILE) == @__FILE__
    Base.exit_on_sigint(false)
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
