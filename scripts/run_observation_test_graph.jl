#!/usr/bin/env julia
"""Run hardware-independent Video/Source and rank-two ndarray observation fixtures.

This local development fixture owns only the graph objects it creates. Closing
standard input stops it. That process-lifetime convention is test coordination,
not an RTC lifecycle, control wire schema, or remote gateway protocol.
"""

include("test_graph_support.jl")

using PipeWireAO
using .TestGraphSupport

const FITS_FACTORY = "api.fits.source"
const STDIN_FD = 0
const OBSERVATION_SCHEMA = "pipewireao/raw-detector-pixels-u16/1"
const VIDEO_SOURCE_NODE = "gui-observation-video-source"
const VIDEO_QUEUE_INPUT_NODE = "gui-observation-video-queue-input"
const VIDEO_NODE = "gui-observation-video-queue-output"
const VIDEO_SAMPLE = "raw-video-frame"
const NDARRAY_SOURCE_NODE = "gui-observation-ndarray-source"
const NDARRAY_QUEUE_INPUT_NODE = "gui-observation-ndarray-queue-input"
const NDARRAY_NODE = "gui-observation-ndarray-queue-output"
const NDARRAY_SAMPLE = "raw-detector-pixels"

const REQUIRED_NODES = (
    VIDEO_SOURCE_NODE,
    VIDEO_QUEUE_INPUT_NODE,
    VIDEO_NODE,
    NDARRAY_SOURCE_NODE,
    NDARRAY_QUEUE_INPUT_NODE,
    NDARRAY_NODE,
)

Base.@kwdef mutable struct Options
    pipewire_build::String = joinpath(workspace_root(), "PipeWireAO", "build")
    plugin_build::String = joinpath(
        workspace_root(),
        "pipewireao-spa-plugins",
        "build-cameras",
    )
    runtime_directory::String = default_runtime_directory()
    installed_plugins::Bool = false
    remote::String = get(ENV, "PIPEWIREAO_REMOTE", TestGraphSupport.REMOTE)
    width::Int = 16
    height::Int = 12
    frames::Int = 16
    rate::String = "60/1"
    help::Bool = false
end

function usage(io::IO=stdout)
    println(
        io,
        "Usage: julia --startup-file=no --project=scripts " *
        "scripts/run_observation_test_graph.jl [options]",
    )
    println(io, "  --pipewire-build PATH     Local PipeWireAO build directory")
    println(io, "  --plugin-build PATH       Local device-plugin build directory")
    println(io, "  --installed-plugins       Use the configured SDK and plugin search paths")
    println(io, "  --runtime-directory PATH  PipeWireAO runtime directory")
    println(io, "  --remote NAME             Existing PipeWireAO remote")
    println(io, "  --width COUNT             Frame width (default: 16)")
    println(io, "  --height COUNT            Frame height (default: 12)")
    println(io, "  --frames COUNT            FITS cube planes (default: 16)")
    println(io, "  --rate NUMERATOR/DENOMINATOR  Frame rate (default: 60/1)")
    return nothing
end

function option_value(arguments, index, option)
    index < length(arguments) || throw(TestGraphError("$option requires a value"))
    return arguments[index + 1]
end

function positive_integer(option, value)
    result = tryparse(Int, value)
    result !== nothing && result > 0 || throw(
        TestGraphError("$option must be a positive integer"),
    )
    return result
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
        if argument == "--installed-plugins"
            options.installed_plugins = true
            index += 1
            continue
        end
        value = option_value(arguments, index, argument)
        if argument == "--pipewire-build"
            options.pipewire_build = value
        elseif argument == "--plugin-build"
            options.plugin_build = value
        elseif argument == "--runtime-directory"
            options.runtime_directory = value
        elseif argument == "--remote"
            options.remote = value
        elseif argument == "--width"
            options.width = positive_integer(argument, value)
        elseif argument == "--height"
            options.height = positive_integer(argument, value)
        elseif argument == "--frames"
            options.frames = positive_integer(argument, value)
        elseif argument == "--rate"
            options.rate = value
        else
            throw(TestGraphError("unknown option: $argument"))
        end
        index += 2
    end
    occursin(r"^[1-9][0-9]*/[1-9][0-9]*$", options.rate) || throw(
        TestGraphError("--rate must be a positive numerator/denominator"),
    )
    return options
end

function fits_card(keyword::AbstractString, value::AbstractString)
    length(keyword) <= 8 || throw(ArgumentError("FITS keyword is too long"))
    card = rpad(keyword, 8) * "= " * lpad(value, 20)
    ncodeunits(card) <= 80 || throw(ArgumentError("FITS card is too long"))
    return rpad(card, 80)
end

function write_u16_fits_cube(
    path::AbstractString,
    width::Integer,
    height::Integer,
    frames::Integer,
)
    all(value -> value > 0, (width, height, frames)) || throw(
        ArgumentError("FITS cube dimensions must be positive"),
    )
    cards = String[
        fits_card("SIMPLE", "T"),
        fits_card("BITPIX", "16"),
        fits_card("NAXIS", "3"),
        fits_card("NAXIS1", string(width)),
        fits_card("NAXIS2", string(height)),
        fits_card("NAXIS3", string(frames)),
        fits_card("BSCALE", "1"),
        fits_card("BZERO", "32768"),
        fits_card("EXTEND", "T"),
        rpad("END", 80),
    ]
    header = join(cards)
    header *= repeat(" ", mod(-ncodeunits(header), 2880))

    payload = UInt8[]
    sizehint!(payload, width * height * frames * 2)
    for frame in 0:(frames - 1), row in 0:(height - 1), column in 0:(width - 1)
        value = UInt16(mod(frame * 1000 + row * 100 + column, 65536))
        encoded = value ⊻ UInt16(0x8000)
        push!(payload, UInt8(encoded >> 8), UInt8(encoded & UInt16(0xff)))
    end
    append!(payload, zeros(UInt8, mod(-length(payload), 2880)))

    open(path, "w") do io
        write(io, header)
        write(io, payload)
    end
    return path
end

function source_properties(path::AbstractString, node_name::AbstractString, rate::AbstractString)
    return Dict(
        "factory.name" => FITS_FACTORY,
        "library.name" => "fits/libspa-fits",
        "node.name" => String(node_name),
        "node.loop.name" => "rtc",
        "node.virtual" => "true",
        "object.linger" => "false",
        "api.fits.path" => String(path),
        "api.fits.sample-rank" => "2",
        "api.fits.rate" => String(rate),
        "api.fits.schema" => OBSERVATION_SCHEMA,
        "api.fits.loop" => "true",
        "api.fits.readiness" => "poll",
        "api.fits.output-mode" => "frame",
    )
end

function video_queue_arguments()
    return "queue.max-buffers=1 " *
           "queue.overflow=drop-oldest " *
           "queue.storage=copy " *
           "queue.media=video/raw " *
           "capture.props={ node.name=$VIDEO_QUEUE_INPUT_NODE media.name=$VIDEO_SAMPLE " *
           "media.class=Video/Sink } " *
           "playback.props={ node.name=$VIDEO_NODE media.class=Video/Source " *
           "media.name=$VIDEO_SAMPLE device.api=pipewireao.queue }"
end

function ndarray_queue_arguments()
    return "queue.max-buffers=1 " *
           "queue.overflow=drop-oldest " *
           "queue.storage=copy " *
           "queue.media=application/ndarray " *
           "capture.props={ node.name=$NDARRAY_QUEUE_INPUT_NODE media.name=$NDARRAY_SAMPLE " *
           "media.class=Data/Sink } " *
           "playback.props={ node.name=$NDARRAY_NODE media.class=Data/Source " *
           "media.name=$NDARRAY_SAMPLE device.api=pipewireao.queue }"
end

function create_observation_graph(
    connection::FixtureConnection,
    path::AbstractString,
    rate::AbstractString,
)
    video_source = nothing
    ndarray_source = nothing
    video_queue = nothing
    ndarray_queue = nothing
    video_link = nothing
    ndarray_link = nothing
    try
        assert_names_available(connection.registry, REQUIRED_NODES)
        video_source = create_object(
            connection.core,
            "spa-node-factory",
            Node;
            properties=source_properties(path, VIDEO_SOURCE_NODE, rate),
        )
        ndarray_source = create_object(
            connection.core,
            "spa-node-factory",
            Node;
            properties=source_properties(path, NDARRAY_SOURCE_NODE, rate),
        )
        roundtrip(video_source)
        roundtrip(ndarray_source)
        video_source_id = wait_for_named_node(connection, VIDEO_SOURCE_NODE)
        ndarray_source_id = wait_for_named_node(connection, NDARRAY_SOURCE_NODE)

        video_queue = load_module(
            connection.context,
            "libpipewire-module-queue";
            arguments=video_queue_arguments(),
        )
        ndarray_queue = load_module(
            connection.context,
            "libpipewire-module-queue";
            arguments=ndarray_queue_arguments(),
        )
        video_queue_input_id = wait_for_named_node(connection, VIDEO_QUEUE_INPUT_NODE)
        ndarray_queue_input_id = wait_for_named_node(connection, NDARRAY_QUEUE_INPUT_NODE)
        video_node_id = wait_for_named_node(connection, VIDEO_NODE)
        ndarray_node_id = wait_for_named_node(connection, NDARRAY_NODE)
        video_link = create_link(connection, video_source_id, video_queue_input_id)
        ndarray_link = create_link(connection, ndarray_source_id, ndarray_queue_input_id)
        return (;
            video_source,
            ndarray_source,
            video_queue,
            ndarray_queue,
            video_link,
            ndarray_link,
            video_node_id,
            ndarray_node_id,
        )
    catch
        ndarray_link === nothing || close(ndarray_link)
        video_link === nothing || close(video_link)
        ndarray_queue === nothing || close(ndarray_queue)
        video_queue === nothing || close(video_queue)
        ndarray_source === nothing || close(ndarray_source)
        video_source === nothing || close(video_source)
        rethrow()
    end
end

function close_observation_graph(graph)
    close(graph.ndarray_link)
    close(graph.video_link)
    close(graph.ndarray_queue)
    close(graph.video_queue)
    close(graph.ndarray_source)
    close(graph.video_source)
    return nothing
end

function main(arguments=ARGS)
    options = parse_arguments(arguments)
    if options.help
        usage()
        return nothing
    end

    if !options.installed_plugins
        pipewire_build = abspath(options.pipewire_build)
        plugin_build = abspath(options.plugin_build)
        ensure_files(
            (
                joinpath(plugin_build, "spa", "plugins", "fits", "libspa-fits.so"),
                joinpath(plugin_build, "src", "modules", "queue", "libpipewire-module-queue.so"),
            ),
        )
        configure_environment!(
            pipewire_build,
            plugin_build,
            abspath(options.runtime_directory);
            remote=options.remote,
        )
    else
        ENV["PIPEWIREAO_RUNTIME_DIR"] = abspath(options.runtime_directory)
        ENV["PIPEWIREAO_REMOTE"] = options.remote
    end

    mktempdir() do directory
        path = write_u16_fits_cube(
            joinpath(directory, "observation-fixture.fits"),
            options.width,
            options.height,
            options.frames,
        )
        connection = open_fixture_connection(remote=options.remote)
        graph = nothing
        try
            graph = create_observation_graph(connection, path, options.rate)
            println(
                "Ready: $VIDEO_NODE (node $(graph.video_node_id)) and " *
                "$NDARRAY_NODE (node $(graph.ndarray_node_id)) on $(options.remote)",
            )
            println("Close standard input or press Enter here to stop this local fixture.")
            flush(stdout)
            stop_source = IOSource(
                connection.loop,
                STDIN_FD,
                LOOP_IO_IN | LOOP_IO_HUP | LOOP_IO_ERR,
                (_source, _fd, _mask) -> quit!(connection.loop),
            )
            try
                run_while_nodes_present(connection, REQUIRED_NODES)
            finally
                close(stop_source)
            end
        finally
            graph === nothing || close_observation_graph(graph)
            close_fixture_connection(connection)
        end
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
