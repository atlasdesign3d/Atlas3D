//! In-app manual: topics in English and Spanish plus a ranked search.
//! Pure data and logic (no GUI) so it can be tested; the window lives in the app.
//! Body lines starting with `# ` are sub-headings, `• ` are list items.

use crate::i18n::Lang;

pub struct Topic {
    /// Stable id (used by "open this topic" links and tests).
    pub id: &'static str,
    pub title: [&'static str; 2],
    /// Extra search words (both languages).
    pub keywords: &'static str,
    pub body: [&'static str; 2],
}

fn idx(l: Lang) -> usize {
    match l {
        Lang::En => 0,
        Lang::Es => 1,
        // Help articles exist only in English and Spanish for now.
        _ => 0,
    }
}

impl Topic {
    pub fn title(&self, l: Lang) -> &'static str {
        self.title[idx(l)]
    }
    pub fn body(&self, l: Lang) -> &'static str {
        self.body[idx(l)]
    }
}

pub const TOPICS: &[Topic] = &[
    Topic {
        id: "start",
        title: ["Getting started", "Primeros pasos"],
        keywords: "start begin new project empezar nuevo proyecto welcome bienvenida",
        body: [
            "ATLAS 3D is a free, lightweight 3D editor: model, sculpt, paint, rig, animate and render. Everything is free for everyone.\n# The first minutes\n• Open the Add menu and pick a shape: it appears at the 3D cursor.\n• Click an object to select it. The orange outline shows what is selected.\n• Press Tab to edit its shape, Tab again to go back to Object mode.\n• Press F3 to search any command by name.\n• Press F1 at any time to open this manual.",
            "ATLAS 3D es un editor 3D libre y ligero: modela, esculpe, pinta, rigea, anima y renderiza. Todo es gratis para todos.\n# Los primeros minutos\n• Abre el menú Añadir y elige una forma: aparece en el cursor 3D.\n• Pulsa un objeto para seleccionarlo. El contorno naranja muestra lo seleccionado.\n• Pulsa Tab para editar su forma y Tab otra vez para volver al modo Objeto.\n• Pulsa F3 para buscar cualquier orden por su nombre.\n• Pulsa F1 en cualquier momento para abrir este manual.",
        ],
    },
    Topic {
        id: "navigate",
        title: ["Moving around the view", "Moverse por la vista"],
        keywords: "orbit pan zoom camera mouse touch finger orbitar mover rueda dedo pinch",
        body: [
            "# Mouse\n• Middle button drag: orbit. Shift + middle drag or right drag: pan. Wheel: zoom.\n• Alt + left drag orbits when you have no middle button.\n# Touch\n• One finger drags to orbit (Touch mode), two fingers pan and pinch to zoom.\n• The view gizmo (top right) snaps to front, side and top views.\n• Focus on Selected frames what you are working on.",
            "# Ratón\n• Arrastrar con el botón central: orbitar. Mayús + central o botón derecho: desplazar. Rueda: zoom.\n• Alt + arrastrar con el izquierdo orbita si no tienes botón central.\n# Táctil\n• Un dedo arrastra para orbitar (modo táctil), dos dedos desplazan y el pellizco hace zoom.\n• El indicador de vista (arriba a la derecha) salta a vista frontal, lateral y superior.\n• Enfocar selección encuadra lo que estás trabajando.",
        ],
    },
    Topic {
        id: "select",
        title: ["Selecting objects", "Seleccionar objetos"],
        keywords: "select outline contour multi shift box all none invert seleccionar contorno",
        body: [
            "• Click selects one object; Shift + click (or Multi-Select) adds or removes objects.\n• The selected objects get an outline in the 3D view; the active one is lighter. Change its thickness or turn it off in Preferences.\n• Select All (A), Select None (Alt + A) and Invert are in the Edit menu.\n• Objects in a group are selected together: touching one selects them all.",
            "• Pulsar selecciona un objeto; Mayús + pulsar (o Selección múltiple) añade o quita objetos.\n• Los objetos seleccionados tienen un contorno en la vista 3D; el activo es más claro. Cambia su grosor o apágalo en Preferencias.\n• Seleccionar todo (A), Quitar selección (Alt + A) e Invertir están en el menú Editar.\n• Los objetos de un grupo se seleccionan juntos: tocar uno selecciona todos.",
        ],
    },
    Topic {
        id: "group",
        title: ["Grouping objects", "Agrupar objetos"],
        keywords: "group ungroup parent join ctrl g agrupar desagrupar",
        body: [
            "Grouping needs no dialog: select two or more objects and press Ctrl + G (or Object > Group Objects). They move, rotate and select together right away.\n• Ungroup Objects separates them again.\n• Grouping is undoable (Ctrl + Z).\n• Group keeps each object independent inside; use Join if you want one single mesh.",
            "Agrupar no necesita ningún diálogo: selecciona dos o más objetos y pulsa Ctrl + G (o Objeto > Agrupar objetos). Se mueven, giran y seleccionan juntos al instante.\n• Desagrupar objetos los separa otra vez.\n• Agrupar se puede deshacer (Ctrl + Z).\n• El grupo mantiene cada objeto independiente por dentro; usa Unir si quieres una sola malla.",
        ],
    },
    Topic {
        id: "transform",
        title: ["Move, rotate and scale", "Mover, rotar y escalar"],
        keywords: "grab move rotate scale snap gizmo transform g r s mover rotar escalar",
        body: [
            "• G moves, R rotates and S scales the selection. Type a number to be exact, Enter or click to confirm, Esc to cancel.\n• Hold Ctrl while moving to snap to steps; the magnet button keeps snapping on.\n• The gizmo handles in the view drag one axis at a time.\n• Clear Location / Rotation / Scale in the Object menu reset the transform.",
            "• G mueve, R rota y S escala la selección. Escribe un número para ser exacto, Intro o clic para confirmar, Esc para cancelar.\n• Mantén Ctrl mientras mueves para saltar por pasos; el botón del imán deja el ajuste siempre activo.\n• Las asas del gizmo en la vista arrastran un eje cada vez.\n• Borrar posición / rotación / escala en el menú Objeto restablecen la transformación.",
        ],
    },
    Topic {
        id: "edit",
        title: ["Editing meshes", "Editar mallas"],
        keywords: "edit mode vertex edge face extrude loop cut subdivide knife editar malla vertice cara",
        body: [
            "• Tab enters Edit mode. Keys 1, 2 and 3 pick vertex, edge or face selection.\n• E extrudes, the Mesh menu has Knife, Subdivide, Dissolve, Fill Holes and more.\n• Proportional editing softly moves the neighbours too.\n• Every step can be undone with Ctrl + Z.",
            "• Tab entra en modo Edición. Las teclas 1, 2 y 3 eligen vértice, arista o cara.\n• E extruye; el menú Malla tiene Cuchillo, Subdividir, Disolver, Rellenar huecos y más.\n• La edición proporcional mueve también suavemente a los vecinos.\n• Cada paso se puede deshacer con Ctrl + Z.",
        ],
    },
    Topic {
        id: "interface",
        title: ["Simple interface and panels", "Interfaz simple y paneles"],
        keywords: "simple basic beginner panels hide toolbar sidebar timeline clean view layout interfaz simplificada ocultar paneles",
        body: [
            "# Simple interface\n• View > Simple Interface hides the advanced menus and the workspace row, leaving the essentials. Switch it off to get everything back.\n# Panels\n• Hide or show the toolbar (T), the properties panel (N), the timeline and the status bar from the View menu.\n• Clean View (F11) hides every panel at once; Show All Panels brings them back.\n• Interface size and touch button size are in Preferences.",
            "# Interfaz simple\n• Ver > Interfaz simple oculta los menús avanzados y la fila de espacios de trabajo, y deja lo esencial. Desactívala para recuperar todo.\n# Paneles\n• Oculta o muestra la barra de herramientas (T), el panel de propiedades (N), la línea de tiempo y la barra de estado desde el menú Ver.\n• Vista limpia (F11) oculta todos los paneles a la vez; Mostrar todos los paneles los devuelve.\n• El tamaño de la interfaz y de los botones táctiles está en Preferencias.",
        ],
    },
    Topic {
        id: "animate",
        title: ["Animation basics", "Animación básica"],
        keywords: "keyframe timeline play dope sheet graph insert key animation animar fotograma",
        body: [
            "• Pick a frame on the timeline, move the object and press I to insert a key. Auto Keying does it for you.\n• Space plays and stops. The Dope Sheet and Graph Editor refine timing and curves.\n• Actions can be saved and mixed in the NLA editor.",
            "• Elige un fotograma en la línea de tiempo, mueve el objeto y pulsa I para insertar una clave. La clave automática lo hace por ti.\n• Espacio reproduce y para. La hoja de dopaje y el editor de gráficas afinan tiempos y curvas.\n• Las acciones se pueden guardar y mezclar en el editor NLA.",
        ],
    },
    Topic {
        id: "render",
        title: ["Rendering and exporting", "Renderizar y exportar"],
        keywords: "render image video gif mp4 export glb obj stl fbx save renderizar exportar",
        body: [
            "• Render > Render Image saves a picture; Render Animation, GIF and MP4 produce movies. Renders always use full quality, whatever the view quality is.\n• File > Export writes GLB, OBJ, STL, FBX, USD and PLY files. Nothing is uploaded anywhere: your files stay on your device.\n• Save often: Ctrl + S. Automatic versions are kept for you under File > Versions.",
            "• Render > Renderizar imagen guarda una imagen; Renderizar animación, GIF y MP4 producen vídeos. Los renders siempre salen a calidad completa, sea cual sea la calidad de la vista.\n• Archivo > Exportar escribe archivos GLB, OBJ, STL, FBX, USD y PLY. No se sube nada a ningún sitio: tus archivos se quedan en tu dispositivo.\n• Guarda a menudo: Ctrl + S. Las versiones automáticas se guardan en Archivo > Versiones.",
        ],
    },
    Topic {
        id: "performance",
        title: ["Slow computer or phone", "Equipo o móvil lento"],
        keywords: "performance slow lag fps quality toaster battery rendimiento lento calidad",
        body: [
            "• Preferences > Quality lets you pick Toaster, Lightweight, Balanced or Advanced.\n• Lower the view resolution or turn on the automatic resolution to keep the view smooth.\n• Save battery redraws playing animations only as often as needed.",
            "• Preferencias > Calidad permite elegir Tostadora, Ligera, Equilibrada o Avanzada.\n• Baja la resolución de la vista o activa la resolución automática para que la vista vaya fluida.\n• Ahorrar batería redibuja las animaciones solo cuando hace falta.",
        ],
    },
    Topic {
        id: "keys",
        title: ["Most useful shortcuts", "Atajos más útiles"],
        keywords: "shortcut keys keyboard f3 f1 tab undo atajos teclado",
        body: [
            "• F1 manual · F3 search commands · Tab edit mode · Ctrl + Z / Ctrl + Shift + Z undo and redo\n• G / R / S move, rotate, scale · Ctrl + G group · Shift + D duplicate · X delete\n• T toolbar · N properties · F11 clean view · A select all\nThe Shortcuts tab lists every command and its key; change them in Preferences.",
            "• F1 manual · F3 buscar órdenes · Tab modo edición · Ctrl + Z / Ctrl + Mayús + Z deshacer y rehacer\n• G / R / S mover, rotar, escalar · Ctrl + G agrupar · Mayús + D duplicar · X borrar\n• T herramientas · N propiedades · F11 vista limpia · A seleccionar todo\nLa pestaña Atajos lista todas las órdenes y su tecla; se cambian en Preferencias.",
        ],
    },
];

pub fn topic(id: &str) -> Option<&'static Topic> {
    TOPICS.iter().find(|t| t.id == id)
}

fn norm(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            'ñ' => 'n',
            c => c.to_lowercase().next().unwrap_or(c),
        })
        .collect()
}

/// Topics matching every word of `query`, best first. An empty query lists all
/// topics in manual order. Titles weigh most, then keywords, then the text.
/// Both languages are searched, so English words work in the Spanish UI.
pub fn search(query: &str, lang: Lang) -> Vec<(&'static Topic, u32)> {
    let words: Vec<String> = query.split_whitespace().map(norm).collect();
    if words.is_empty() {
        return TOPICS.iter().map(|t| (t, 0)).collect();
    }
    let mut out: Vec<(&'static Topic, u32)> = Vec::new();
    for t in TOPICS {
        let title_cur = norm(t.title(lang));
        let title_all = format!("{} {}", norm(t.title[0]), norm(t.title[1]));
        let kw = norm(t.keywords);
        let body_all = format!("{} {}", norm(t.body[0]), norm(t.body[1]));
        let mut score = 0u32;
        let mut all = true;
        for w in &words {
            let mut s = 0;
            if title_cur.contains(w.as_str()) {
                s += 12;
            } else if title_all.contains(w.as_str()) {
                s += 8;
            }
            if kw.contains(w.as_str()) {
                s += 5;
            }
            if body_all.contains(w.as_str()) {
                s += 2;
            }
            if s == 0 {
                all = false;
                break;
            }
            score += s;
        }
        if all {
            out.push((t, score));
        }
    }
    out.sort_by_key(|x| std::cmp::Reverse(x.1));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_is_complete_in_both_languages() {
        let mut ids = std::collections::HashSet::new();
        for t in TOPICS {
            assert!(ids.insert(t.id), "duplicate id {}", t.id);
            for i in 0..2 {
                assert!(t.title[i].len() > 3, "{} title {i}", t.id);
                assert!(t.body[i].len() > 60, "{} body {i}", t.id);
            }
            assert_ne!(t.title[0], t.title[1], "{} not translated", t.id);
            assert_ne!(t.body[0], t.body[1], "{} not translated", t.id);
        }
    }

    #[test]
    fn empty_query_lists_everything() {
        assert_eq!(search("  ", Lang::En).len(), TOPICS.len());
    }

    #[test]
    fn finds_group_topic_in_both_languages() {
        assert_eq!(search("group", Lang::En)[0].0.id, "group");
        assert_eq!(search("agrupar", Lang::Es)[0].0.id, "group");
        // English word in the Spanish UI still works.
        assert!(search("outline", Lang::Es).iter().any(|(t, _)| t.id == "select"));
    }

    #[test]
    fn accents_and_case_do_not_matter() {
        let a = search("ANIMACION", Lang::Es);
        assert_eq!(a[0].0.id, "animate");
        assert_eq!(search("Línea de tiempo", Lang::Es)[0].0.id, "interface");
    }

    #[test]
    fn all_words_must_match_and_unknown_gives_nothing() {
        assert!(search("zzzqqq", Lang::En).is_empty());
        assert!(search("group zzzqqq", Lang::En).is_empty());
    }

    #[test]
    fn title_match_ranks_above_body_match() {
        let r = search("render", Lang::En);
        assert_eq!(r[0].0.id, "render");
    }
}
