#!/usr/bin/env julia
"""Attach pixel calibration and an ndarray queue to a running video graph."""

include("test_graph_support.jl")

using PipeWireAO
using .TestGraphSupport

const CALIBRATION_FACTORY = "api.calculon.pixel-calibration"
const CALIBRATION_NODE = "pixel-calibration"
const ASSEMBLY_FACTORY = "api.calculon.frame-assembly"
const ASSEMBLY_NODE = "frame-assembly"
const QUEUE_INPUT_NODE = "calibrated-pixels-queue-input"
const QUEUE_OUTPUT_NODE = "calibrated-pixels-queue-output"
const SAMPLE = "calibrated-pixels"
const ROW_BLOCK_SAMPLE = "pipewireao/calibrated-pixel-row-block-f32/1"
const FRAME_SAMPLE = "pipewireao/calibrated-pixels-f32/1"
const IDENTITY_PROFILE =
    "sha256:aeb08edf099ba558e689f31204f47b17c0f9563b1142ff22c3dfb9c139a74e0f"
const PROFILE_PATTERN = r"^sha256:[0-9a-f]{64}$"

Base.@kwdef mutable struct Options
    pipewire_build::String = joinpath(workspace_root(), "PipeWireAO", "build")
    plugin_build::String = joinpath(
        workspace_root(),
        "pipewireao-spa-plugins",
        "build-cameras",
    )
    runtime_directory::String = default_runtime_directory()
    source::String = "video-queue-output"
    profile::String = IDENTITY_PROFILE
    row_block_rows::Int = 1
    help::Bool = false
end

struct FixedGrayFormat
    width::UInt32
    height::UInt32
    rate::SPA.Fraction
    pixel_format::UInt32
end

function usage(io::IO=stdout)
    println(
        io,
        "Usage: julia --startup-file=no --project=scripts " *
        "scripts/run_pixel_calibration_test_graph.jl [options]",
    )
    println(io, "  --pipewire-build PATH     Local PipeWireAO build directory")
    println(io, "  --plugin-build PATH       Local algorithm-plugin build directory")
    println(io, "  --runtime-directory PATH  PipeWireAO runtime directory")
    println(io, "  --source NAME             Video/Source node to calibrate")
    println(io, "  --profile SHA256          Calibration profile identity")
    println(io, "  --row-block-rows COUNT    Rows per progressive block")
    return nothing
end

function option_value(arguments, index, option)
    index < length(arguments) || throw(TestGraphError("$option requires a value"))
    return arguments[index + 1]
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
        elseif argument == "--runtime-directory"
            options.runtime_directory = value
        elseif argument == "--source"
            options.source = value
        elseif argument == "--profile"
            options.profile = value
        elseif argument == "--row-block-rows"
            options.row_block_rows = try
                parse(Int, value)
            catch
                throw(TestGraphError("--row-block-rows must be an integer"))
            end
        else
            throw(TestGraphError("unknown option: $argument"))
        end
        index += 2
    end
    return options
end

function fixed_gray_format(parameter::Pod)
    info = try
        VideoInfoRaw(parameter)
    catch error
        throw(
            TestGraphError(
                "pixel calibration requires a fixed raw-video format: " *
                sprint(showerror, error),
            ),
        )
    end
    info.format in UInt32.((Video.GRAY8, Video.GRAY16_LE, Video.GRAY16_BE)) || throw(
        TestGraphError(
            "pixel calibration requires GRAY8, GRAY16_LE, or GRAY16_BE video",
        ),
    )
    info.size.width > 0 && info.size.height > 0 || throw(
        TestGraphError("pixel calibration requires a positive video extent"),
    )
    info.framerate.num > 0 && info.framerate.denom > 0 || throw(
        TestGraphError(
            "pixel calibration requires a positive declared frame rate; enable and " *
            "set the source frame-rate control before attaching this graph",
        ),
    )
    return FixedGrayFormat(
        info.size.width,
        info.size.height,
        info.framerate,
        info.format,
    )
end

function negotiated_gray_format(connection::FixtureConnection, node_id::Integer)
    global_objects = globals(connection.registry)
    node_global = findfirst(
        global_object -> global_object.id == UInt32(node_id),
        global_objects,
    )
    node_global === nothing && throw(TestGraphError("node $node_id is not available"))
    global_object = global_objects[node_global]
    parameter_id = get(global_object.properties, "device.api", nothing) ==
                   "pipewireao.queue" ? SPA.PARAM_ENUM_FORMAT : SPA.PARAM_FORMAT
    output_port = node_output_port(connection.registry, node_id)
    parameters = enum_port_params(connection, output_port, parameter_id)
    length(parameters) == 1 || throw(
        TestGraphError(
            "video source node $node_id must advertise one fixed format; " *
            "found $(length(parameters))",
        ),
    )
    return fixed_gray_format(only(parameters))
end

format_rate(format::FixedGrayFormat) = "$(format.rate.num)/$(format.rate.denom)"

function validate_profile(profile::AbstractString)
    occursin(PROFILE_PATTERN, profile) || throw(
        TestGraphError(
            "calibration profile must use sha256:<64 lowercase hexadecimal characters>",
        ),
    )
    return String(profile)
end

function calibration_properties(format::FixedGrayFormat, profile::AbstractString)
    profile_id = validate_profile(profile)
    return Dict(
        "factory.name" => CALIBRATION_FACTORY,
        "node.name" => CALIBRATION_NODE,
        "media.name" => SAMPLE,
        "node.loop.name" => "rtc",
        "api.calculon.detector-size" => "$(format.width)x$(format.height)",
        "api.calculon.detector-rate" => format_rate(format),
        "api.calculon.detector-profile" => profile_id,
    )
end

function assembly_properties(
    format::FixedGrayFormat,
    profile::AbstractString,
    block_rows::Integer,
)
    profile_id = validate_profile(profile)
    height = Int(format.height)
    0 < block_rows < height && height % block_rows == 0 || throw(
        TestGraphError(
            "frame assembly block rows must be positive, smaller than the frame height, " *
            "and divide it",
        ),
    )
    return Dict(
        "factory.name" => ASSEMBLY_FACTORY,
        "node.name" => ASSEMBLY_NODE,
        "media.name" => SAMPLE,
        "node.loop.name" => "rtc",
        "api.calculon.frame-size" => "$(format.width)x$(format.height)",
        "api.calculon.frame-rate" => format_rate(format),
        "api.calculon.row-block-rows" => string(block_rows),
        "api.calculon.row-block-schema" => ROW_BLOCK_SAMPLE,
        "api.calculon.frame-schema" => FRAME_SAMPLE,
        "api.calculon.ndarray-profile" => profile_id,
        "api.calculon.ndarray-element-type" => "F32_LE",
        "api.calculon.ndarray-layout" => "row-major",
    )
end

function ndarray_queue_arguments()
    return "queue.max-buffers=1 " *
           "queue.overflow=drop-oldest " *
           "queue.storage=lease " *
           "queue.media=application/ndarray " *
           "capture.props={ node.name=$QUEUE_INPUT_NODE media.name=$SAMPLE " *
           "media.class=Data/Sink } " *
           "playback.props={ node.name=$QUEUE_OUTPUT_NODE media.name=$SAMPLE " *
           "media.class=Data/Source device.api=pipewireao.queue }"
end

function main(arguments=ARGS)
    options = parse_arguments(arguments)
    if options.help
        usage()
        return nothing
    end

    pipewire_build = abspath(options.pipewire_build)
    plugin_build = abspath(options.plugin_build)
    runtime_directory = abspath(options.runtime_directory)
    ensure_files(
        (
            joinpath(plugin_build, "spa", "plugins", "calculon", "libspa-calculon.so"),
            joinpath(
                plugin_build,
                "src",
                "modules",
                "queue",
                "libpipewire-module-queue.so",
            ),
        ),
    )
    configure_environment!(pipewire_build, plugin_build, runtime_directory)

    connection = open_fixture_connection()
    calibration = nothing
    assembly = nothing
    queue = nothing
    links = Link[]
    try
        nodes = named_nodes(connection.registry)
        source_ids = get(nodes, options.source, UInt32[])
        length(source_ids) == 1 || throw(
            TestGraphError(
                "video source $(repr(options.source)) must resolve once; " *
                "found $(length(source_ids))",
            ),
        )
        source_id = only(source_ids)
        assert_names_available(
            connection.registry,
            (CALIBRATION_NODE, ASSEMBLY_NODE, QUEUE_INPUT_NODE, QUEUE_OUTPUT_NODE),
        )
        format = negotiated_gray_format(connection, source_id)

        calibration = create_object(
            connection.core,
            SPA_NODE_FACTORY,
            Node;
            properties=calibration_properties(format, options.profile),
        )
        roundtrip(calibration)
        calibration_id = wait_for_named_node(connection, CALIBRATION_NODE)

        assembly = create_object(
            connection.core,
            SPA_NODE_FACTORY,
            Node;
            properties=assembly_properties(format, options.profile, options.row_block_rows),
        )
        roundtrip(assembly)
        assembly_id = wait_for_named_node(connection, ASSEMBLY_NODE)

        queue = load_module(
            connection.context,
            "libpipewire-module-queue";
            arguments=ndarray_queue_arguments(),
        )
        queue_input_id = wait_for_named_node(connection, QUEUE_INPUT_NODE)
        queue_output_id = wait_for_named_node(connection, QUEUE_OUTPUT_NODE)

        push!(links, create_fixture_link(connection, calibration_id, assembly_id))
        push!(links, create_fixture_link(connection, assembly_id, queue_input_id))
        push!(links, create_fixture_link(connection, source_id, calibration_id))

        println(
            "Ready: $(options.source) -> $CALIBRATION_NODE -> $ASSEMBLY_NODE -> " *
            "capacity-one ndarray queue -> $QUEUE_OUTPUT_NODE (node $queue_output_id)",
        )
        println("Open config/operator-views.example.yaml; press Ctrl-C here to stop.")
        run_while_nodes_present(
            connection,
            (
                options.source,
                CALIBRATION_NODE,
                ASSEMBLY_NODE,
                QUEUE_INPUT_NODE,
                QUEUE_OUTPUT_NODE,
            ),
        )
    finally
        foreach(close, Iterators.reverse(links))
        queue === nothing || close(queue)
        assembly === nothing || close(assembly)
        calibration === nothing || close(calibration)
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
