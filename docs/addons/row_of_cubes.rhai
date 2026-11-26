// name: Row of Cubes
// description: Adds five cubes in a row, each one a different shade.
// author: ATLAS 3D
// version: 1.0

for i in 0..5 {
    let c = add_primitive("cube");
    set_location(c, i * 3, 0, 0);
    set_color(c, i / 4.0, 0.4, 1.0 - i / 4.0);
}
