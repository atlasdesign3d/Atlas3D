// name: Rainbow Colors
// description: Paints the selected objects with colors that run from red to blue.
// author: ATLAS 3D
// version: 1.0

let ids = selected();
let n = ids.len();
for i in 0..n {
    let t = if n > 1 { i.to_float() / (n - 1).to_float() } else { 0.0 };
    set_color(ids[i], 1.0 - t, 0.3, t);
}
