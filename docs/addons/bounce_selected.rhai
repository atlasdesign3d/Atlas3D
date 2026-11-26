// name: Bounce Selected
// description: Makes every selected object jump up and down over 24 frames.
// author: ATLAS 3D
// version: 1.0

for id in selected() {
    let z = location(id)[2];
    set_key(id, "location.2", 1, z);
    set_key(id, "location.2", 12, z + 2.0);
    set_key(id, "location.2", 24, z);
}
toast("Bounce added to " + selected().len() + " object(s)");
