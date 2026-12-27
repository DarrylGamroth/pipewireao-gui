#!/usr/bin/env julia
# Read-only simulation fixture. Load the instrument owner's optics, graph admission,
# metadata and queue helpers from the supplied simulations checkout.
length(ARGS) in (2, 3) && (length(ARGS) == 2 || ARGS[3] == "--check") ||
    error("Usage: run_focal_plane_observer.jl SIMULATIONS OUTPUT [--check]")
const SIMULATIONS = abspath(ARGS[1])
include(joinpath(SIMULATIONS, "tools/satellite-spots.jl"))
include(joinpath(SIMULATIONS, "tools/satellite_spots/simulation.jl"))
include(joinpath(SIMULATIONS, "tools/satellite_spots/graph.jl"))

module Science
import YAML
import ..SIMULATIONS
include(joinpath(SIMULATIONS, "tools/focal-plane.jl"))
end

function camera(name, schema, shape, metadata)
    return stream_options(Float32, shape, schema, 2; name, metadata)
end

function product(graph, key)
    format = FG.output_formats(graph.graph)[key]
    return stream_options(format.element_type, format.shape, format.schema, 2;
        name=String(key))
end

function detector(name, title, image, spots, fit, predictions, radius, kind)
    binding(port) = (; node_name="demo-" * port.node_name, media_name=port.media_name)
    source = binding(image)
    if kind == "satellite_orders"
        source = (; source..., optical_classification="unfringed")
    end
    focal_plane = (; detector_shape=image.format.shape, detector_schema=image.schema,
        spots=binding(spots), registration=binding(fit), kind,
        predicted_xy=predictions, aperture_px=radius)
    return (; id=name, title, kind="ndarray", source, egui=(; focal_plane))
end

function with_queues(f, ports)
    core = core_configuration("unused", EXPOSURE)
    modules = core["context.modules"]
    filter!(m -> m["name"] != "libpipewire-module-queue", modules)
    links = map(ports) do port
        capture = port.node_name * "-input"
        mod = queue_module(capture, "demo-" * port.node_name, port.metadata)
        props = mod["args"]["playback.props"]
        props["media.name"] = port.media_name
        props["media.class"] = "Data/Source"
        push!(modules, mod)
        (port.node_name, capture)
    end
    CalibrationObservation.with_private_core(core) do remote
        with_array_streams(ports; remote, input=map(_ -> false, ports)) do owner
            ArrayLinks.with_links(owner, links) do
                ready = timedwait(10; pollint=0.01) do
                    all(eachindex(ports)) do i
                        with_array_stream(owner, i) do stream
                            stream_state(stream) == PipeWireAO.LibPipeWire.PW_STREAM_STATE_STREAMING
                        end
                    end
                end
                ready == :ok || error("Detector queues did not negotiate")
                f(owner, remote)
            end
        end
    end
end

function camera_clock(rate)
    rng = Random.RandomDevice()
    domain = AcquisitionDomain(ntuple(_ -> rand(rng, UInt8), 16))
    return (; domain, duration=div(1_000_000_000, rate))
end

function receipt(camera, seq, role=nothing)
    frame = exposure(camera, seq, role, nothing)
    return (; frame.identity, frame.pts, frame.duration,
        optical_classification=role, lost_samples=0)
end

function publish!(owner, first, arrays, sample)
    for (i, array) in enumerate(arrays)
        stage_pipewire_array!(owner, first + i - 1, array; sample.identity, sample.pts,
            sample.duration, optical_classification=i == 1 ? sample.optical_classification : nothing) ||
            error("Detector stream stalled")
    end
end

function observe!(owner, remote, directory, model, panel; check=false)
    (; profile, paired, other, fringed, unfringed, capture, rate, science_rate) = model
    scc = camera_clock(rate)
    science = camera_clock(science_rate)
    opd = zeros(Float32, size(unfringed.entrance))
    previous = prior = nothing
    for n in 1:(check ? 3 : typemax(Int))
        # Slow display playback, with one adjacent pair in model time per update.
        tilt = (0.1cospi(n / 12), 0.1sinpi(n / 12))
        first = receipt(scc, 2n - 1, OPTICAL_FRINGED)
        last = receipt(scc, 2n, OPTICAL_UNFRINGED)
        step!(paired, SpotSimulation.propagate!(fringed, opd, tilt), first, previous)
        image = SpotSimulation.propagate!(unfringed, opd, tilt)
        result = step!(paired, image, last, first)
        only(result.event) == 2 || error("SCC exposures were not paired")
        current = receipt(science, n)
        pixels = capture()
        fit = Science.step!(other, pixels, current, prior)
        if check
            @assert length(result.orders) == 80 && all(iszero, result.orders[1:10:end])
            @assert all(iszero, result.orders[8:10:end]) && all(iszero, result.grid[1:9:end])
            @assert length(fit.apertures) == 42 && all(iszero, fit.apertures[1:7:end])
            @assert iszero(fit.registration[1])
        end
        previous, prior = last, current
        publish!(owner, 1, (image, result.orders, result.grid), last)
        publish!(owner, 4, (pixels, fit.apertures, fit.registration), current)
        trigger_process!(owner)
        if !isnothing(panel)
            source = (; kind="simulation", last.identity.sequence, last.identity.generation,
                domain=bytes2hex(collect(last.identity.domain.bytes)), pts_ns=last.pts,
                duration_ns=last.duration, fringed_sequence=first.identity.sequence,
                pair_interval_ns=last.pts-first.pts, last.lost_samples)
            panel(image, SatelliteGraph.graph_observation(profile, paired, source, 2))
        end
        if n == 1
            println("SCC status ", result.orders[1:10:end], " fringe ", result.orders[8:10:end],
                " science ", fit.apertures[1:7:end], " grids ", result.grid[1:9:end],
                " registration ", fit.registration[1])
            println("Remote ", remote)
            flush(stdout)
            write(joinpath(directory, "remote"), remote)
        end
        sleep(0.5)
    end
end

function run_demo(directory, model, science_plan, science_profile, schema; check=false)
    (; profile, paired, other) = model
    ports = (camera("scc", schema, profile.spec.shape, CHOPPED),
        product(paired, :orders), product(paired, :grid),
        camera("science", science_profile.schema, science_profile.shape, EXPOSURE),
        product(other, :apertures), product(other, :registration))
    predictions = [xy for family in SpotObserver.families(profile)
        for xy in SpotObserver.family(profile, family).plan.predictions]
    view = [
        detector("scc", "SPIDERS SCC", ports[1:3]..., predictions,
            profile.plan.method.aperture_px, "satellite_orders"),
        detector("science", "Focal-plane detector", ports[4:6]..., science_plan.predictions,
            science_plan.method.aperture_px, "aperture_photometry"),
    ]
    mkpath(directory)
    write(joinpath(directory, "views.yaml"), JSON.json((; schema_version=11, view)))
    panel = check ? nothing : SpotPanel.local_display(profile)
    with_queues(ports) do owner, remote
        try
            observe!(owner, remote, directory, model, panel; check)
        finally
            path = joinpath(directory, "remote")
            isfile(path) && read(path, String) == remote && rm(path)
        end
    end
end

function main(directory)
    ispath(directory) && !isempty(readdir(directory)) &&
        error("Use a fresh output directory for each observer")
    root = joinpath(SIMULATIONS, "spiders/simulation/experiments")
    camera_config = Science.YAML.load_file(joinpath(root, "satellite-session.yaml"))["camera"]
    rate, schema = camera_config["rate_hz"], camera_config["schema"]
    profile = SpotObserver.profile(joinpath(root, "satellite-spots.yaml"))
    fringed = SpotSimulation.prepare_exposure(profile, "fringed")
    unfringed = SpotSimulation.prepare_exposure(profile, "unfringed")
    paired = SatelliteGraph.prepare_diagnostics(profile, schema, cld(1_000_000_000, rate); rate)
    science = Science.focal_profile(joinpath(SIMULATIONS, "tools/focal_plane/example/profile.yaml"))
    plan = Science.focal_calibration(science).plan
    other = Science.prepare_document(Science.focal_graph(science, plan), science.rate)
    model = (; profile, paired, other, fringed, unfringed, rate, science_rate=science.rate,
        capture=Science.optical_source(science))
    run_demo(directory, model, plan, science, schema; check=length(ARGS) == 3)
end

abspath(PROGRAM_FILE) == (@__FILE__) && main(abspath(ARGS[2]))
