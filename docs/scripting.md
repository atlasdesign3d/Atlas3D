# Scripts y complementos / Scripting and add-ons

ATLAS 3D embeds [Rhai](https://rhai.rs), a small, safe scripting language written in pure Rust
(it also runs on Android). Open **Scripts → Script Editor…**, write a script and press **Run**
(or **Alt+P**). **Scripts → Script Console** runs one line at a time; variables stay between lines.

Every script run is **one undo step**. If a script fails, the scene is left exactly as it was.

## Safety

* There is no network access at all.
* `read_text`, `write_text` and `file_exists` only work inside the **project folder** (the folder of the
  open `.atlas` file). Absolute paths and `..` are refused. An add-on that needs more must declare
  `// permissions: files` and the user must tick *Allow it to read and write any file* in Preferences.
* A script that runs for too long is stopped automatically.
* Scripts run in Object Mode.

## Language in one minute

```rust
let x = 3;                     // variables
for i in 0..5 { print(i); }    // loops (0..5 is 0,1,2,3,4)
if x > 2 { print("big"); }     // conditions
fn double(n) { n * 2 }         // functions
let list = [1, 2, 3];          // arrays; list.len(), list.push(4)
```

Numbers can be written `1` or `1.0` in every ATLAS function. Objects are whole numbers (ids).

## API

**Read the scene**

| Function | What it does |
|---|---|
| `objects()` | ids of all objects |
| `selected()`, `active()` | selected ids; active id (`-1` if none) |
| `find("Cube")` | id by name (`-1` if missing) |
| `exists(id)`, `name(id)`, `kind(id)`, `parent(id)` | information about an object |
| `cursor()` | 3D cursor `[x, y, z]` |

**Create / remove** (new objects appear at the 3D cursor and become the selection)

| Function | What it does |
|---|---|
| `add_primitive("cube")` | `cube plane grid circle "uv sphere" "ico sphere" cylinder cone torus` |
| `add_cube()` | shortcut for a cube |
| `add_light("point"/"sun"/"spot")`, `add_camera()`, `add_empty()` | |
| `add_mesh(name, verts, faces)` | e.g. `add_mesh("Tri", [[0,0,0],[1,0,0],[0,1,0]], [[0,1,2]])` |
| `duplicate(id)`, `delete(id)`, `rename(id, name)` | |
| `set_parent(id, parent)` (`-1` clears), `set_visible(id, bool)` | |

**Transform** (rotation in degrees, Z up)

`location(id)`, `rotation(id)`, `scale(id)` return `[x, y, z]`.
`set_location(id, x, y, z)` (or `set_location(id, [x, y, z])`), `set_rotation`, `set_scale`, `move_by(id, dx, dy, dz)`.

**Meshes**: `vert_count(id)`, `face_count(id)`, `verts(id)`, `set_vert(id, i, x, y, z)`, `shade_smooth(id, true)`.

**Materials**: `color(id)`, `set_color(id, r, g, b)` / `set_color(id, r, g, b, a)`, `set_metallic`, `set_roughness`, `set_emission`.

**Animation**

| Function | What it does |
|---|---|
| `frame()`, `set_frame(f)` | current frame |
| `frame_range()`, `set_frame_range(start, end)`, `fps()` | |
| `insert_key(id, "location")` / `insert_key(id, "location", frame)` | groups: `location rotation scale color emission power fov` |
| `set_key(id, "location.2", frame, value)` | one channel (`.0 .1 .2` = X Y Z) |
| `clear_keys(id)` | |

**Selection and messages**: `select(id)`, `select_only(id)`, `select_all()`, `deselect_all()`, `toast("text")`, `print(x)`.

**Files** (project folder only): `read_text(path)`, `write_text(path, text)`, `file_exists(path)`.

## Add-ons

An add-on is a `.rhai` file in the **add-ons folder** (*Preferences → Add-ons* shows the path and has
**Open folder**, **Reload Add-ons** and **Create example add-on**; it also works on Android).
Each add-on is one command: it appears in the **Scripts** menu and in the **F3** search once it is turned on
in Preferences (new add-ons start turned off). The first comment lines describe it:

```rust
// name: Row of Cubes
// description: Adds five cubes in a row, each one a different shade.
// author: Your name
// version: 1.0
// permissions: files      (only if it needs files outside the project)

for i in 0..5 {
    let c = add_primitive("cube");
    set_location(c, i * 3, 0, 0);
}
```

You can also write a script in the editor and press **Save as add-on**.
More examples: [`docs/addons/`](addons/).
