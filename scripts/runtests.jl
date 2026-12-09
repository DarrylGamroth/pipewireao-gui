using Test
using PipeWireAO

include("test_export_actuator_layout.jl")

module EGrabberFixture
include("run_egrabber_test_graph.jl")
end

module IrisFixture
include("run_iris_test_graph.jl")
end

module PixelCalibrationFixture
include("run_pixel_calibration_test_graph.jl")
end

module ObservationFixture
include("run_observation_test_graph.jl")
end

const EGrabber = EGrabberFixture
const Iris = IrisFixture
const PixelCalibration = PixelCalibrationFixture
const Observation = ObservationFixture

@testset "eGrabber Video/Source fixture" begin
    options = EGrabber.Options()
    properties = EGrabber.source_properties(options)
    @test properties["factory.name"] == "api.egrabber.source"
    @test properties["api.egrabber.output-mode"] == "frame"
    @test properties["node.loop.name"] == "rtc"
    @test properties["node.name"] == "video-source"
    @test properties["media.name"] == "raw-video-frame"
    @test properties["api.egrabber.interface-index"] == "0"
    @test properties["api.egrabber.device-index"] == "0"
    @test properties["api.egrabber.stream-index"] == "0"
    @test options.plugin_build == joinpath(
        EGrabber.workspace_root(), "pipewireao-spa-plugin-egrabber", "build",
    )
    @test options.queue_build == joinpath(
        EGrabber.workspace_root(), "pipewireao-spa-plugins-core", "build",
    )

    selected = EGrabber.Options(serial="device-1", user_id="science")
    selected_properties = EGrabber.source_properties(selected)
    @test selected_properties["api.egrabber.serial"] == "device-1"
    @test selected_properties["api.egrabber.user-id"] == "science"
    @test !haskey(selected_properties, "api.egrabber.camera-serial")

    queue_arguments = EGrabber.queue_module_arguments()
    @test contains(queue_arguments, "queue.max-buffers=1")
    @test contains(queue_arguments, "queue.overflow=drop-oldest")
    @test contains(queue_arguments, "queue.storage=lease")
    @test !contains(queue_arguments, "queue.storage=copy")
    @test contains(queue_arguments, "queue.media=video/raw")
    @test contains(queue_arguments, "node.name=video-queue-input")
    @test contains(queue_arguments, "node.name=video-queue-output")
    @test count("media.name=raw-video-frame", queue_arguments) == 2

    @test_throws EGrabber.TestGraphError EGrabber.parse_arguments(["--buffer-count", "1"])
    parsed = EGrabber.parse_arguments(["--producer", "coaxlink", "--control", "remote"])
    @test parsed.producer == "coaxlink"
    @test parsed.control == "remote"
    indexed = EGrabber.parse_arguments([
        "--plugin-build", "/test/egrabber", "--queue-build", "/test/core",
        "--interface-index", "1", "--device-index", "2", "--stream-index", "3",
    ])
    indexed_properties = EGrabber.source_properties(indexed)
    @test indexed.plugin_build == "/test/egrabber"
    @test indexed.queue_build == "/test/core"
    @test indexed_properties["api.egrabber.interface-index"] == "1"
    @test indexed_properties["api.egrabber.device-index"] == "2"
    @test indexed_properties["api.egrabber.stream-index"] == "3"
    for option in ("--interface-index", "--device-index", "--stream-index")
        for value in ("-1", "bad", string(Int64(typemax(Cint)) + 1))
            @test_throws EGrabber.TestGraphError EGrabber.parse_arguments([option, value])
        end
        @test_throws EGrabber.TestGraphError EGrabber.parse_arguments([option])
    end
    @test_throws EGrabber.TestGraphError EGrabber.parse_arguments(["--queue-build"])

    environment_keys = (
        "PIPEWIREAO_CONFIG_DIR", "PIPEWIREAO_SPA_PLUGIN_DIR", "PIPEWIREAO_MODULE_DIR",
        "PIPEWIREAO_RUNTIME_DIR", "PIPEWIREAO_REMOTE", "PIPEWIREAO_LOG_SYSTEMD",
    )
    withenv((key => get(ENV, key, nothing) for key in environment_keys)...) do
        EGrabber.configure_environment!(
            "/test/pipewire", "/test/egrabber", "/test/runtime";
            module_build="/test/core",
        )
        @test ENV["PIPEWIREAO_SPA_PLUGIN_DIR"] == "/test/egrabber/spa/plugins:/test/pipewire/spa/plugins"
        @test ENV["PIPEWIREAO_MODULE_DIR"] == "/test/core/src/modules/queue:/test/pipewire/src/modules"
        @test ENV["PIPEWIREAO_RUNTIME_DIR"] == "/test/runtime"
        @test ENV["PIPEWIREAO_REMOTE"] == "pipewire-ao-0"
        EGrabber.configure_environment!("/test/pipewire", "/test/plugins", "/test/runtime")
        @test ENV["PIPEWIREAO_MODULE_DIR"] == "/test/plugins/src/modules/queue:/test/pipewire/src/modules"
    end
end

@testset "Iris video fixture" begin
    arguments = ["--remote", "/tmp/test/pipewire-ao-0", "--producer", "/test/producer.cti"]
    options = Iris.parse_arguments(arguments)
    @test options.remote == "/tmp/test/pipewire-ao-0"
    properties = Iris.source_properties(options)
    @test properties == Dict(
        "factory.name" => "api.iris.source",
        "node.loop.name" => "iris",
        "node.name" => "iris-video-source",
        "media.name" => "raw-video-frame",
        "api.iris.producer" => "/test/producer.cti",
        "api.iris.stream-index" => "0",
        "api.iris.acquisition-control" => "remote-and-stream",
    )

    selected = Iris.parse_arguments([arguments; "--serial"; "test-serial"; "--interface-id"; "if0"])
    selected_properties = Iris.source_properties(selected)
    @test selected_properties["api.iris.serial-number"] == "test-serial"
    @test selected_properties["api.iris.interface-id"] == "if0"

    indexed = Iris.parse_arguments([
        arguments; "--interface-id"; "if0"; "--device-id"; "cam0"; "--stream-index"; "1";
        "--buffer-count"; "5"; "--acquisition-control"; "stream-only"
    ])
    indexed_properties = Iris.source_properties(indexed)
    @test indexed_properties["api.iris.interface-id"] == "if0"
    @test indexed_properties["api.iris.device-id"] == "cam0"
    @test indexed_properties["api.iris.stream-index"] == "1"
    @test indexed_properties["api.iris.buffer-count"] == "5"
    @test indexed_properties["api.iris.acquisition-control"] == "stream-only"

    @test_throws Iris.TestGraphError Iris.parse_arguments(arguments[3:4])
    @test_throws Iris.TestGraphError Iris.parse_arguments(arguments[1:2])
    @test_throws Iris.TestGraphError Iris.parse_arguments(["--remote", "default", arguments[3:4]...])
    for extra in (
        ["--device-id", "cam0"], ["--interface-id", "if0"],
        ["--serial", "sn", "--interface-id", "if0", "--device-id", "cam0"],
        ["--buffer-count", "0"], ["--stream-index", "-1"], ["--stream-index", "4294967296"],
        ["--acquisition-control", "invalid"], ["--serial"], ["--obsolete", "value"],
    )
        @test_throws Iris.TestGraphError Iris.parse_arguments(vcat(arguments, extra))
    end
end

@testset "hardware-independent observation fixture" begin
    parsed = Observation.parse_arguments(
        [
            "--remote",
            "test-remote",
            "--width",
            "9",
            "--height",
            "7",
            "--frames",
            "3",
            "--rate",
            "120/1",
        ],
    )
    @test parsed.remote == "test-remote"
    @test (parsed.width, parsed.height, parsed.frames) == (9, 7, 3)
    @test parsed.rate == "120/1"
    @test_throws Observation.TestGraphError Observation.parse_arguments(["--width", "0"])
    @test_throws Observation.TestGraphError Observation.parse_arguments(["--rate", "60"])

    mktempdir() do directory
        path = Observation.write_u16_fits_cube(joinpath(directory, "fixture.fits"), 3, 2, 2)
        bytes = read(path)
        @test length(bytes) == 5760
        header = String(bytes[1:2880])
        @test startswith(header, "SIMPLE  =                    T")
        @test contains(header, "NAXIS1  =                    3")
        @test contains(header, "NAXIS2  =                    2")
        @test contains(header, "NAXIS3  =                    2")
        @test contains(header, "BZERO   =                32768")
        @test bytes[2881:2884] == UInt8[0x80, 0x00, 0x80, 0x01]
    end

    properties = Observation.source_properties(
        "/tmp/fixture.fits",
        Observation.VIDEO_SOURCE_NODE,
        "60/1",
    )
    @test properties["factory.name"] == "api.fits.source"
    @test properties["library.name"] == "fits/libspa-fits"
    @test properties["api.fits.sample-rank"] == "2"
    @test properties["api.fits.schema"] == "pipewireao/raw-detector-pixels-u16/1"
    @test properties["api.fits.readiness"] == "timerfd"

    video_queue = Observation.video_queue_arguments()
    ndarray_queue = Observation.ndarray_queue_arguments()
    for queue in (video_queue, ndarray_queue)
        @test contains(queue, "queue.max-buffers=1")
        @test contains(queue, "queue.overflow=drop-oldest")
        @test contains(queue, "queue.storage=copy")
    end
    @test contains(video_queue, "queue.media=video/raw")
    @test contains(video_queue, "media.class=Video/Source")
    @test contains(ndarray_queue, "queue.media=application/ndarray")
    @test contains(ndarray_queue, "media.class=Data/Source")
end

@testset "test-graph discovery" begin
    Global = PipeWireAO.Global
    node = Global(
        UInt32(10),
        UInt32(0),
        "PipeWire:Interface:Node",
        UInt32(3),
        Dict("node.name" => "video-source"),
    )
    duplicate = Global(
        UInt32(11),
        UInt32(0),
        "PipeWire:Interface:Node",
        UInt32(3),
        Dict("node.name" => "video-source"),
    )
    port = Global(
        UInt32(21),
        UInt32(0),
        "PipeWire:Interface:Port",
        UInt32(3),
        Dict("node.id" => "10", "port.direction" => "out"),
    )
    names = EGrabber.TestGraphSupport.named_nodes([node, duplicate, port])
    @test names["video-source"] == UInt32[10, 11]
    @test EGrabber.TestGraphSupport.global_node_id(port) == UInt32(10)

    camera = Global(
        UInt32(30),
        UInt32(0),
        "PipeWire:Interface:Node",
        UInt32(3),
        Dict("node.name" => "egrabber_source.camera-serial"),
    )
    selected = EGrabber.created_source_node([node, duplicate, port, camera], UInt32(30))
    @test selected.id == UInt32(30)
    @test selected.properties["node.name"] == "egrabber_source.camera-serial"
    @test EGrabber.created_source_node([node, duplicate, camera], UInt32(11)).id == UInt32(11)
    @test_throws EGrabber.TestGraphError EGrabber.created_source_node([node, camera], UInt32(99))
    @test_throws EGrabber.TestGraphError EGrabber.created_source_node([node, port], UInt32(21))
    unnamed = Global(UInt32(31), UInt32(0), "PipeWire:Interface:Node", UInt32(3), Dict{String,String}())
    @test_throws EGrabber.TestGraphError EGrabber.created_source_node([unnamed], UInt32(31))
end

@testset "pixel-calibration fixture" begin
    for pixel_format in (
        PipeWireAO.Video.GRAY8,
        PipeWireAO.Video.GRAY16_LE,
        PipeWireAO.Video.GRAY16_BE,
    )
        parameter = PipeWireAO.video_format(
            format=pixel_format,
            size=PipeWireAO.SPA.Rectangle(640, 480),
            framerate=PipeWireAO.SPA.Fraction(30, 1),
            id=PipeWireAO.SPA.PARAM_FORMAT,
        )
        format = PixelCalibration.fixed_gray_format(parameter)
        @test (format.width, format.height) == (640, 480)
        @test PixelCalibration.format_rate(format) == "30/1"
    end

    rgb = PipeWireAO.video_format(
        format=PipeWireAO.Video.RGB,
        size=PipeWireAO.SPA.Rectangle(640, 480),
        framerate=PipeWireAO.SPA.Fraction(30, 1),
    )
    @test_throws PixelCalibration.TestGraphError PixelCalibration.fixed_gray_format(rgb)

    format = PixelCalibration.FixedGrayFormat(
        UInt32(640),
        UInt32(480),
        PipeWireAO.SPA.Fraction(30, 1),
        UInt32(PipeWireAO.Video.GRAY16_LE),
    )
    profile = "sha256:" * repeat("a", 64)
    calibration = PixelCalibration.calibration_properties(format, profile)
    @test calibration["factory.name"] == "api.calculon.pixel-calibration"
    @test calibration["api.calculon.detector-size"] == "640x480"
    @test calibration["api.calculon.detector-rate"] == "30/1"

    assembly = PixelCalibration.assembly_properties(format, profile, 8)
    @test assembly["factory.name"] == "api.calculon.frame-assembly"
    @test assembly["api.calculon.row-block-rows"] == "8"
    @test assembly["api.calculon.row-block-schema"] ==
          "pipewireao/calibrated-pixel-row-block-f32/1"
    @test assembly["api.calculon.frame-schema"] ==
          "pipewireao/calibrated-pixels-f32/1"
    @test_throws PixelCalibration.TestGraphError PixelCalibration.assembly_properties(
        format,
        profile,
        7,
    )
    @test_throws PixelCalibration.TestGraphError PixelCalibration.calibration_properties(
        format,
        repeat("a", 64),
    )

    queue_arguments = PixelCalibration.ndarray_queue_arguments()
    @test contains(queue_arguments, "queue.max-buffers=1")
    @test contains(queue_arguments, "queue.overflow=drop-oldest")
    @test contains(queue_arguments, "queue.storage=lease")
    @test contains(queue_arguments, "queue.media=application/ndarray")
    @test contains(queue_arguments, "node.name=calibrated-pixels-queue-input")
    @test contains(queue_arguments, "media.class=Data/Sink")
    @test contains(queue_arguments, "node.name=calibrated-pixels-queue-output")
    @test contains(queue_arguments, "media.class=Data/Source")
end
