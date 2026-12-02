#!/usr/bin/env julia
# GUI-owned offline presentation fixture. This is not an RTC or device protocol.
using YAML

const MAX_LAYOUT_BYTES = 1024 * 1024
const MAX_ACTUATORS = 4096
const MAX_GRID_AXIS = 4096
const MAX_METADATA_BYTES = 4096

function checked_grid_shape(shape)
    length(shape) == 2 || throw(ArgumentError("grid shape must have two axes"))
    all(n -> n isa Integer && !(n isa Bool) && 1 <= n <= MAX_GRID_AXIS, shape) ||
        throw(ArgumentError("grid axes must be integers in 1:$MAX_GRID_AXIS"))
    return Int[shape...]
end

function positions_from_prepared_layout(layout::AbstractMatrix{Bool}, coordinates::AbstractMatrix)
    Base.require_one_based_indexing(layout, coordinates)
    shape = checked_grid_shape(size(layout))
    size(coordinates, 2) == 2 || throw(ArgumentError("coordinate positions must have two columns"))
    1 <= size(coordinates, 1) <= MAX_ACTUATORS ||
        throw(ArgumentError("coordinate count must be in 1:$MAX_ACTUATORS"))
    count(identity, layout) == size(coordinates, 1) ||
        throw(ArgumentError("coordinate count does not match the actuator layout"))
    positions = Vector{Int}[]
    seen = Set{Tuple{Int,Int}}()
    for row in axes(coordinates, 1)
        values = coordinates[row, :]
        all(v -> v isa Real && !(v isa Bool) && isfinite(v) && isinteger(v), values) ||
            throw(ArgumentError("source coordinates must be finite integers"))
        all(axis -> 1 <= values[axis] <= shape[axis], 1:2) ||
            throw(ArgumentError("source coordinate lies outside the grid"))
        position = (Int(values[1]), Int(values[2]))
        layout[position...] || throw(ArgumentError("coordinate is not an actuator site"))
        position in seen && throw(ArgumentError("source coordinates repeat a site"))
        push!(seen, position)
        push!(positions, collect(position))
    end
    return shape, positions
end

function layout_fixture(name, command_order, axis_labels, shape, positions)
    shape = checked_grid_shape(shape)
    length(axis_labels) == 2 || throw(ArgumentError("two axis labels are required"))
    for value in (name, command_order, axis_labels...)
        value isa AbstractString && !isempty(strip(value)) &&
            ncodeunits(value) <= MAX_METADATA_BYTES ||
            throw(ArgumentError("metadata must be nonempty strings of at most $MAX_METADATA_BYTES bytes"))
    end
    1 <= length(positions) <= MAX_ACTUATORS || throw(ArgumentError("invalid actuator count"))
    seen = Set{Tuple{Int,Int}}()
    for position in positions
        length(position) == 2 || throw(ArgumentError("positions must have two coordinates"))
        all(axis -> position[axis] isa Integer && !(position[axis] isa Bool) &&
                    1 <= position[axis] <= shape[axis], 1:2) ||
            throw(ArgumentError("position lies outside the source grid"))
        point = (Int(position[1]), Int(position[2]))
        point in seen && throw(ArgumentError("positions repeat a site"))
        push!(seen, point)
    end
    return Dict(
        "schema_version" => 1,
        "name" => name,
        "command_order" => command_order,
        "axis_labels" => collect(axis_labels),
        "grid_shape" => shape,
        "command_positions" => positions,
    )
end

function serialize_fixture(fixture)
    output = IOBuffer()
    YAML.write(output, fixture)
    bytes = take!(output)
    length(bytes) <= MAX_LAYOUT_BYTES || throw(ArgumentError("serialized fixture exceeds 1 MiB"))
    return String(bytes)
end

function export_layout(arguments)
    length(arguments) == 1 || throw(ArgumentError("expected ACTUATOR_LAYOUT.yaml"))
    path = only(arguments)
    filesize(path) <= MAX_LAYOUT_BYTES || throw(ArgumentError("source layout exceeds 1 MiB"))
    layout = YAML.load_file(path)
    return layout_fixture(
        layout["name"], layout["command_order"], layout["axis_labels"],
        layout["grid_shape"], layout["command_positions"],
    )
end

if abspath(PROGRAM_FILE) == @__FILE__
    try
        print(stdout, serialize_fixture(export_layout(ARGS)))
    catch error
        println(stderr, "Actuator-layout export failed: ", sprint(showerror, error))
        exit(1)
    end
end
