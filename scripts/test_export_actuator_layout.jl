module ActuatorLayoutFixture
include("export_actuator_layout.jl")
end

@testset "offline actuator-layout exporter" begin
    exporter = ActuatorLayoutFixture
    mktempdir() do directory
        path = joinpath(directory, "layout.yaml")
        exporter.YAML.write_file(path, Dict(
            "name" => "Synthetic layout",
            "command_order" => "physical",
            "axis_labels" => ["source column", "source row"],
            "grid_shape" => [3, 2],
            "command_positions" => [[3, 1], [1, 2], [3, 2]],
        ))
        fixture = exporter.export_layout([path])
        @test fixture["grid_shape"] == [3, 2]
        @test fixture["command_positions"] == [[3, 1], [1, 2], [3, 2]]
        @test_throws ArgumentError exporter.export_layout([path, path])
    end

    # Synthetic sparse mask in Julia's first-axis-fast ordering. No owner
    # package, geometry, maps, or calibration artifacts are required by tests.
    layout = Bool[0 1 0; 1 0 1]
    coordinates = [2.0 1.0; 1.0 2.0; 2.0 3.0]
    shape, positions = exporter.positions_from_prepared_layout(layout, coordinates)
    @test shape == [2, 3]
    @test positions == [[2, 1], [1, 2], [2, 3]]
    @test positions == [collect(Tuple(p)) for p in findall(layout)]
    @test exporter.positions_from_prepared_layout(view(layout, :, :), view(coordinates, :, :)) ==
          (shape, positions)
    @test exporter.positions_from_prepared_layout(layout, coordinates[[3, 1, 2], :])[2] ==
          positions[[3, 1, 2]] # Preserve published order even if it is not sorted.
    @test_throws ArgumentError exporter.positions_from_prepared_layout(layout, coordinates[1:2, :])
    @test_throws ArgumentError exporter.positions_from_prepared_layout(layout, coordinates[:, 1:1])
    @test_throws ArgumentError exporter.positions_from_prepared_layout(layout, [2 1; 2 1; 2 3])
    @test_throws ArgumentError exporter.positions_from_prepared_layout(layout, [2 1; 1 2; 3 3])
    @test_throws ArgumentError exporter.positions_from_prepared_layout(layout, [2 1; 1 2; 1 3])
    @test_throws ArgumentError exporter.positions_from_prepared_layout(layout, [2 1; 1 2; 2 2.5])
    @test_throws ArgumentError exporter.positions_from_prepared_layout(layout, [2 1; 1 2; 2 NaN])
    @test_throws ArgumentError exporter.positions_from_prepared_layout(layout, [2 1; 1 2; 2 Inf])
    @test_throws ArgumentError exporter.positions_from_prepared_layout(layout, [2 1; 1 2; 0 3])
    @test_throws ArgumentError exporter.positions_from_prepared_layout(falses(0, 2), zeros(0, 2))

    fixture = exporter.layout_fixture(
        "Synthetic layout", "published source ordering",
        ["first source axis", "second source axis"], shape, positions,
    )
    serialized = exporter.serialize_fixture(fixture)
    @test exporter.YAML.load(serialized) == fixture
    @test Set(keys(fixture)) == Set([
        "schema_version", "name", "command_order", "axis_labels",
        "grid_shape", "command_positions",
    ])
    @test ncodeunits(serialized) < exporter.MAX_LAYOUT_BYTES
    @test_throws ArgumentError exporter.layout_fixture(
        repeat("x", 4097), "order", ["x", "y"], [2, 3], positions,
    )
    @test_throws ArgumentError exporter.layout_fixture(
        "name", " ", ["x", "y"], [2, 3], positions,
    )
    @test_throws ArgumentError exporter.layout_fixture(
        "name", "order", ["x", "y"], [2, 3], [[2, 1], [2, 1]],
    )
    @test_throws ArgumentError exporter.layout_fixture(
        "name", "order", ["x", "y"], [2, 3], [[0, 1]],
    )
    @test_throws ArgumentError exporter.serialize_fixture(Dict("oversized" => repeat("x", 1024 * 1024)))
    @test_throws ArgumentError exporter.export_layout(String[])
end
