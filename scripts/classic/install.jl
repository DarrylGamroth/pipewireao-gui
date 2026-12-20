# Load the simulator extension in the same process as the cold export.
using PipeWireAORTC, AdaptiveOpticsSim, AdaptiveOpticsSimPipeWireHIL
using PipeWireAORTC: InstrumentExport, SessionInstall, SessionCLI

function install_classic(arguments)
    args = SessionInstall.install_arguments(arguments; required = SessionCLI.DEPLOY_OPTIONS)
    environment = PipeWireAORTC.SiteRuntime.selected(args.site_runtime)
    profile = InstrumentExport.load_profile(args.profile; host = args.host)
    return mktempdir() do staging
        package = joinpath(staging, "application")
        manifest = joinpath(environment, "Manifest.toml")
        InstrumentExport.prepare(args.instrument, package; profile, manifest)
        SessionInstall.install((; args..., package, site_project = environment, instrument_project = true))
    end
end

println(install_classic(ARGS))
