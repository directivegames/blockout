use super::*;
use crate::check;

/// A box brush from corner to corner, as the editor writes it.
fn brush([x0, y0, z0]: [i32; 3], [x1, y1, z1]: [i32; 3], shader: &str) -> String {
    let side = |a: [i32; 3], b: [i32; 3], c: [i32; 3]| {
        let p = |v: [i32; 3]| format!("( {} {} {} )", v[0], v[1], v[2]);
        format!("{} {} {} {shader} 0 0 0 0.5 0.5 0 0 0\n", p(a), p(b), p(c))
    };
    format!(
        "{{\n{}{}{}{}{}{}}}\n",
        side([x0, y0, z0], [x0, y1, z0], [x0, y0, z1]),
        side([x1, y0, z0], [x1, y0, z1], [x1, y1, z0]),
        side([x0, y0, z0], [x0, y0, z1], [x1, y0, z0]),
        side([x0, y1, z0], [x1, y1, z0], [x0, y1, z1]),
        side([x0, y0, z0], [x1, y0, z0], [x0, y1, z0]),
        side([x0, y0, z1], [x0, y1, z1], [x1, y0, z1]),
    )
}

/// Two platforms, 256 units apart in height, with a jump pad between them,
/// a teleporter back, a lift, a curve, a slope, and things to pick up.
fn sample() -> String {
    let slope = "{
( 0 -256 0 ) ( 0 -128 0 ) ( 0 -256 64 ) base/slope 0 0 0 1 1 0 0 0
( 128 -256 0 ) ( 128 -256 64 ) ( 128 -128 0 ) base/slope 0 0 0 1 1 0 0 0
( 0 -128 0 ) ( 128 -128 0 ) ( 0 -128 64 ) base/slope 0 0 0 1 1 0 0 0
( 0 -256 0 ) ( 128 -256 0 ) ( 0 -128 0 ) base/slope 0 0 0 1 1 0 0 0
( 0 -256 0 ) ( 0 -128 64 ) ( 128 -256 0 ) base/slope 0 0 0 1 1 0 0 0
}\n";
    let patch = "{\npatchDef2\n{\nbase/pipe\n( 3 3 0 0 0 )\n(
( ( -256 -256 0 0 0 ) ( -256 -192 0 0 0 ) ( -256 -128 0 0 0 ) )
( ( -192 -256 0 0 0 ) ( -192 -192 0 0 0 ) ( -192 -128 0 0 0 ) )
( ( -192 -256 64 0 0 ) ( -192 -192 64 0 0 ) ( -192 -128 64 0 0 ) )
)\n}\n}\n";
    let world = [
        brush([-512, -512, -16], [512, 512, 0], "base/floor"),
        brush([-512, 768, 240], [512, 1280, 256], "base/floor"),
        brush([-600, -600, 900], [600, 1400, 916], "skies/blue"),
        brush([-600, -600, 0], [-584, 600, 128], "common/clip"),
        slope.to_string(),
        patch.to_string(),
    ]
    .concat();
    let gadget = |fields: &str, shapes: String| format!("{{\n{fields}\n{shapes}}}\n");
    [
        format!(
            "// made up\n{{\n\"classname\" \"worldspawn\"\n\"message\" \"^1Test ^7Yard\"\n{world}}}\n"
        ),
        gadget(
            "\"classname\" \"trigger_push\"\n\"target\" \"up\"",
            brush([-64, 384, 0], [64, 512, 8], "common/trigger"),
        ),
        gadget("\"classname\" \"target_position\"\n\"targetname\" \"up\"\n\"origin\" \"0 720 400\"", String::new()),
        gadget(
            "\"classname\" \"trigger_teleport\"\n\"target\" \"back\"",
            brush([400, 1200, 256], [480, 1264, 352], "common/trigger"),
        ),
        gadget("\"classname\" \"misc_teleporter_dest\"\n\"targetname\" \"back\"\n\"origin\" \"-300 0 32\"\n\"angle\" \"0\"", String::new()),
        gadget(
            "\"classname\" \"func_plat\"\n\"height\" \"248\"",
            brush([-512, 640, 240], [-384, 768, 256], "base/metal"),
        ),
        gadget("\"classname\" \"info_player_deathmatch\"\n\"origin\" \"0 0 40\"\n\"angle\" \"90\"", String::new()),
        gadget("\"classname\" \"info_player_deathmatch\"\n\"origin\" \"300 1000 296\"\n\"angle\" \"180\"", String::new()),
        gadget("\"classname\" \"weapon_railgun\"\n\"origin\" \"0 1000 300\"", String::new()),
        gadget("\"classname\" \"light\"\n\"origin\" \"0 0 200\"", String::new()),
    ]
    .concat()
}

fn has<'a>(l: &'a Level, name: &str) -> &'a Piece {
    l.get(name).unwrap_or_else(|| {
        let names: Vec<&str> = l.pieces.iter().map(|p| p.name()).collect();
        panic!("no {name} in {names:?}")
    })
}

#[test]
fn an_editor_file_becomes_a_level_in_metres() {
    let got = from_map(&sample(), "yard").unwrap();
    let l = &got.level;
    assert_eq!(l.name, "yard: Test Yard");
    let Piece::Block(b) = has(l, "floor_1") else {
        panic!()
    };
    assert_eq!((b.w, b.h, b.d, b.y), (32.0, 0.5, 32.0, -0.5));
    // North is up the map's y, which is our -z.
    let Piece::Block(b) = has(l, "floor_2") else {
        panic!()
    };
    assert_eq!((b.x, b.z, b.y + b.h), (0.0, -32.0, 8.0));
    let Piece::Brush(slope) = has(l, "solid_1") else {
        panic!()
    };
    assert_eq!(slope.points.len(), 6);
    assert!(matches!(has(l, "curve_1"), Piece::Curve(c) if c.points.len() == 9));
    assert!(matches!(has(l, "clip_1"), Piece::Block(b) if b.role == Role::Blocker));
    // The sky is left out.
    let highest = build(l).bounds.unwrap().max.y;
    assert!(highest < 12.0, "{highest}");
    let start = l.start().unwrap();
    assert_eq!(
        (start.x, start.y, start.z, start.facing),
        (0.0, 0.0, 0.0, 0.0)
    );
    let spawn = l.markers().find(|m| m.marker == MarkerType::Spawn).unwrap();
    assert_eq!((spawn.y, spawn.facing), (8.0, 270.0));
    let Piece::Marker(gun) = has(l, "railgun_1") else {
        panic!()
    };
    assert!((gun.y - 8.0).abs() < 1e-3, "{}", gun.y);
    let Piece::Lift(lift) = has(l, "lift_1") else {
        panic!()
    };
    assert_eq!((lift.y, lift.to_y), (-0.25, 7.5));
    assert_eq!(l.floors.len(), 2);
}

#[test]
fn the_checks_go_up_by_jump_pad_and_find_everything() {
    let mut l = from_map(&sample(), "yard").unwrap().level;
    let whole = |l: &Level| {
        let r = check(l);
        let errors: Vec<String> = r
            .problems
            .iter()
            .filter(|p| p.severity == crate::Severity::Error)
            .map(|p| p.message.clone())
            .collect();
        errors
    };
    assert_eq!(whole(&l), Vec::<String>::new());
    // Without the ways up, the upper half is out of reach.
    l.pieces
        .retain(|p| !matches!(p, Piece::JumpPad(_) | Piece::Lift(_)));
    // One error says so for all that is up there.
    let errors = whole(&l);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains(", nor "), "{errors:?}");
}

/// The tables of a finished level with the shapes and texts of an editor
/// file.
fn lumps(raw: &Raw, text: &str) -> Vec<Vec<u8>> {
    let mut lumps: Vec<Vec<u8>> = vec![Vec::new(); 17];
    let int = |v: usize| (v as i32).to_le_bytes();
    let vector = |v: DVec3| v.as_vec3().to_array().map(f32::to_le_bytes).concat();
    // Shaders: solid, player clip, water, trigger.
    for (surface, contents) in [(0u32, 1u32), (0, 0x1_0000), (4, 1), (0, 0x4000_0000)] {
        lumps[1].extend([0; 64]);
        lumps[1].extend(surface.to_le_bytes());
        lumps[1].extend(contents.to_le_bytes());
    }
    let (mut brushes, mut sides, mut faces, mut verts) = (0, 0, 0, 0);
    for m in &raw.models {
        let c: Vec<DVec3> = m.brushes.iter().flat_map(|b| corners(&b.planes)).collect();
        lumps[7].extend(vector(c.iter().copied().reduce(DVec3::min).unwrap()));
        lumps[7].extend(vector(c.iter().copied().reduce(DVec3::max).unwrap()));
        for v in [faces, m.patches.len(), brushes, m.brushes.len()] {
            lumps[7].extend(int(v));
        }
        for b in &m.brushes {
            let shader = match b.stuff {
                Stuff::Is(Role::Solid) => 0,
                Stuff::Is(_) => 1,
                Stuff::Nothing if raw.models.len() > 1 && std::ptr::eq(m, &raw.models[0]) => 2,
                Stuff::Nothing => 3,
            };
            for v in [sides, b.planes.len(), shader] {
                lumps[8].extend(int(v));
            }
            for (n, d) in &b.planes {
                lumps[9].extend(int(sides));
                lumps[9].extend(int(shader));
                lumps[2].extend(vector(*n));
                lumps[2].extend((*d as f32).to_le_bytes());
                sides += 1;
            }
            brushes += 1;
        }
        for p in &m.patches {
            let mut row = [0usize; 26];
            (row[2], row[3], row[4]) = (2, verts, p.points.len());
            (row[24], row[25]) = (p.width, p.points.len() / p.width);
            lumps[13].extend(row.map(int).concat());
            for v in &p.points {
                lumps[10].extend(vector(*v));
                lumps[10].extend([0; 32]);
                verts += 1;
            }
            faces += 1;
        }
    }
    lumps[0] = text.as_bytes().to_vec();
    lumps[0].push(0);
    lumps
}

/// A finished level with these tables.
fn file(lumps: &[Vec<u8>]) -> Vec<u8> {
    let int = |v: usize| (v as i32).to_le_bytes();
    let mut out = b"IBSP".to_vec();
    out.extend(int(46));
    let mut at = 8 + 17 * 8;
    for l in lumps {
        out.extend(int(at));
        out.extend(int(l.len()));
        at += l.len();
    }
    out.extend(lumps.concat());
    out
}

/// The entities of a file, without their shapes, as a finished level has
/// them.
fn entities(raw: &Raw) -> String {
    let mut s = String::new();
    for (i, e) in raw.entities.iter().enumerate() {
        s += "{\n";
        for (k, v) in &e.fields {
            s += &format!("\"{k}\" \"{v}\"\n");
        }
        if let Some(m) = e.model.filter(|_| i > 0) {
            s += &format!("\"model\" \"*{m}\"\n");
        }
        s += "}\n";
    }
    s
}

fn sample_bsp() -> Vec<u8> {
    let raw = map::read(&sample()).unwrap();
    file(&lumps(&raw, &entities(&raw)))
}

#[test]
fn a_finished_level_gives_the_same_as_the_editor_file() {
    let from_text = from_map(&sample(), "yard").unwrap().level;
    let from_file = from_bsp(&sample_bsp(), "yard").unwrap().level;
    assert_eq!(from_text.pieces.len(), from_file.pieces.len());
    for (a, b) in from_text.pieces.iter().zip(&from_file.pieces) {
        assert_eq!(a.name(), b.name());
        let (a, b) = [a, b]
            .map(|p| crate::geom::piece_bounds(&from_text, p).unwrap())
            .into();
        assert!(a.min.distance(b.min) < 0.001 && a.max.distance(b.max) < 0.001);
    }
}

#[test]
fn a_damaged_file_is_an_error_and_not_a_crash() {
    let good = sample_bsp();
    assert!(from_bsp(b"IBSP", "x").is_err());
    for cut in (0..good.len()).step_by(97) {
        let _ = from_bsp(&good[..cut], "x");
    }
    for i in (0..good.len()).step_by(31) {
        let mut bad = good.clone();
        bad[i] ^= 0xff;
        let _ = from_bsp(&bad, "x");
    }
    let text = sample();
    for cut in (0..text.len()).step_by(61) {
        let _ = from_map(&text[..cut], "x");
    }
}

/// A zip file with these files in it, packed.
fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (name, bytes) in files {
        let packed = miniz_oxide::deflate::compress_to_vec(bytes, 6);
        let at = out.len() as u32;
        let mut sizes = 0u32.to_le_bytes().to_vec();
        sizes.extend((packed.len() as u32).to_le_bytes());
        sizes.extend((bytes.len() as u32).to_le_bytes());
        sizes.extend((name.len() as u16).to_le_bytes());
        sizes.extend(0u16.to_le_bytes());
        out.extend(b"PK\x03\x04\x14\0\0\0\x08\0\0\0\0\0");
        out.extend(&sizes);
        out.extend(name.as_bytes());
        out.extend(packed);
        list.extend(b"PK\x01\x02\x14\0\x14\0\0\0\x08\0\0\0\0\0");
        list.extend(&sizes);
        list.extend([0; 10]);
        list.extend(at.to_le_bytes());
        list.extend(name.as_bytes());
    }
    let (at, size, n) = (out.len() as u32, list.len() as u32, files.len() as u16);
    out.extend(list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(n.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    out
}

#[test]
fn a_pk3_file_lists_its_levels_and_gives_each() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pak0.pk3");
    let bsp = sample_bsp();
    let files: [(&str, &[u8]); 3] = [
        ("maps/yard.bsp", &bsp),
        ("maps/Yard2.bsp", &bsp),
        ("sound/hit.wav", b"noise"),
    ];
    std::fs::write(&path, zipped(&files)).unwrap();
    assert_eq!(levels_in(&path).unwrap(), ["yard", "yard2"]);
    let l = import(&path, Some("Yard2")).unwrap().level;
    assert_eq!(l.name, "yard2: Test Yard");
    let err = format!("{:#}", import(&path, None).unwrap_err());
    assert!(err.contains("say which"), "{err}");
    let err = format!("{:#}", import(&path, Some("q3dm0")).unwrap_err());
    assert!(err.contains("yard, yard2"), "{err}");
}

/// A level with these shapes in the world and these gadgets.
fn made_of(shapes: &[String], gadgets: &[(&str, String)]) -> Imported {
    let mut text = format!("{{\n\"classname\" \"worldspawn\"\n{}}}\n", shapes.concat());
    for (fields, shapes) in gadgets {
        text += &format!("{{\n{fields}\n{shapes}}}\n");
    }
    from_map(&text, "made").unwrap()
}

#[test]
fn an_item_over_the_seam_between_two_floors_lies_on_them() {
    let l = made_of(
        &[
            brush([-256, -256, -16], [0, 256, 0], "base/floor"),
            brush([0, -256, -16], [256, 256, 0], "base/floor"),
            brush([-256, -256, -400], [256, 256, -384], "base/floor"),
        ],
        &[(
            "\"classname\" \"item_health\"\n\"origin\" \"0 0 40\"",
            String::new(),
        )],
    )
    .level;
    let item = l.markers().next().unwrap();
    assert!(item.y.abs() < 1e-3, "{}", item.y);
}

#[test]
fn a_slanted_jump_pad_throws_higher_than_a_flat_one() {
    // A thin plate that rises 128 units over 128 units to the north.
    let slanted = "{
( -64 0 0 ) ( -64 128 128 ) ( -64 0 8 ) common/trigger 0 0 0 1 1 0 0 0
( 64 0 0 ) ( 64 0 8 ) ( 64 128 128 ) common/trigger 0 0 0 1 1 0 0 0
( 0 0 0 ) ( 0 0 1 ) ( 1 0 0 ) common/trigger 0 0 0 1 1 0 0 0
( 0 128 0 ) ( 1 128 0 ) ( 0 128 1 ) common/trigger 0 0 0 1 1 0 0 0
( 0 0 0 ) ( 1 0 0 ) ( 0 128 128 ) common/trigger 0 0 0 1 1 0 0 0
( 0 0 8 ) ( 0 128 136 ) ( 1 0 8 ) common/trigger 0 0 0 1 1 0 0 0
}
";
    let throw = |pad: String| {
        let got = made_of(
            &[brush([-256, -256, -16], [256, 1024, 0], "base/floor")],
            &[
                ("\"classname\" \"trigger_push\"\n\"target\" \"up\"", pad),
                (
                    "\"classname\" \"target_position\"\n\"targetname\" \"up\"\n\"origin\" \"0 400 320\"",
                    String::new(),
                ),
            ],
        );
        let Piece::JumpPad(p) = has(&got.level, "jump_pad_1").clone() else {
            panic!()
        };
        p
    };
    // The feet rise as far as the middle of the pad is below its target.
    let flat = throw(brush([-64, 0, 0], [64, 128, 8], "common/trigger"));
    assert!((flat.to_y - 10.0).abs() < 0.4, "{}", flat.to_y);
    assert!((flat.to_z + 12.5).abs() < 0.5, "{}", flat.to_z);
    // Up along the plate first, and from its upper end as far again.
    let rise = (320.0 - 68.0) / 32.0;
    let slanted = throw(slanted.to_string());
    assert!(
        slanted.to_y > rise + 0.7 && slanted.to_y < rise + 4.5,
        "{} {rise}",
        slanted.to_y
    );
}

#[test]
fn swinging_parts_are_left_out_and_said() {
    let got = made_of(
        &[brush([-256, -256, -16], [256, 256, 0], "base/floor")],
        &[(
            "\"classname\" \"func_pendulum\"\n\"speed\" \"60\"",
            brush([-8, -64, 32], [8, 64, 128], "base/axe"),
        )],
    );
    assert_eq!(got.level.pieces.len(), 1);
    let notes = got.notes.join(" ");
    assert!(notes.contains("swinging parts"), "{notes}");
}

#[test]
fn only_the_parts_asked_for_are_read_from_a_large_zip_file() {
    use std::io::{Cursor, Read, Seek, SeekFrom};
    struct Counted(Cursor<Vec<u8>>, std::rc::Rc<std::cell::Cell<usize>>);
    impl Read for Counted {
        fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(to)?;
            self.1.set(self.1.get() + n);
            Ok(n)
        }
    }
    impl Seek for Counted {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }
    // Bytes that do not pack well.
    let mut x = 1u32;
    let noise: Vec<u8> = (0..1_000_000)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect();
    let bytes = zipped(&[("large.bin", &noise), ("maps/small.bsp", b"small")]);
    assert!(bytes.len() > 900_000);
    let count = std::rc::Rc::new(std::cell::Cell::new(0));
    let mut zip = zip::Zip::open(Counted(Cursor::new(bytes), count.clone())).unwrap();
    assert_eq!(zip.read("maps/small.bsp").unwrap(), b"small");
    assert!(count.get() < 100_000, "{}", count.get());
    assert_eq!(zip.read("large.bin").unwrap(), noise);
}

/// A floor and a flame with pictures, a solid no one sees beside the floor,
/// and a place that ends where the floor does.
fn painted() -> Vec<u8> {
    let shapes = [
        brush([-64, -64, -16], [64, 64, 0], "base/floor"),
        brush([64, -64, -16], [80, 64, 0], "base/floor"),
        brush([0, 0, 0], [32, 8, 32], "common/trigger"),
        brush([-640, -640, -32], [640, 640, 0], "common/trigger"),
    ];
    let text = format!("{{\n\"classname\" \"worldspawn\"\n{}}}\n", shapes.concat());
    let raw = map::read(&text).unwrap();
    let mut l = lumps(&raw, &entities(&raw));
    l[1].clear();
    let looks = [
        ("textures/t/stone", 0u32, 1u32),
        ("textures/common/caulk", 0x80, 1),
        ("textures/t/flame", 0, 0x2000_0000),
        ("textures/common/trigger", 0x80, 0x4000_0000),
    ];
    for (name, surface, contents) in looks {
        let mut row = name.as_bytes().to_vec();
        row.resize(64, 0);
        l[1].extend(row);
        l[1].extend(surface.to_le_bytes());
        l[1].extend(contents.to_le_bytes());
    }
    // One look for each brush, on all its sides.
    for i in 0..4 {
        let look = (i as i32).to_le_bytes();
        l[8][i * 12 + 8..][..4].copy_from_slice(&look);
        for s in i * 6..i * 6 + 6 {
            l[9][s * 8 + 4..][..4].copy_from_slice(&look);
        }
    }
    let faces: [(i32, [f32; 3], [[f32; 3]; 4]); 2] = [
        (
            0,
            [0.0, 0.0, 1.0],
            [
                [-64.0, -64.0, 0.0],
                [-64.0, 64.0, 0.0],
                [64.0, 64.0, 0.0],
                [64.0, -64.0, 0.0],
            ],
        ),
        (
            2,
            [0.0, -1.0, 0.0],
            [
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 32.0],
                [32.0, 0.0, 32.0],
                [32.0, 0.0, 0.0],
            ],
        ),
    ];
    for (i, (look, normal, corners)) in faces.iter().enumerate() {
        let mut row = [[0u8; 4]; 26];
        for (at, v) in [(0, *look), (2, 1), (3, i as i32 * 4), (4, 4)] {
            row[at] = v.to_le_bytes();
        }
        for k in 0..3 {
            row[21 + k] = normal[k].to_le_bytes();
        }
        l[13].extend(row.concat());
        for c in corners {
            // A picture is 64 units wide and 128 high.
            let down = if *look == 0 { c[1] } else { c[2] };
            for v in [c[0], c[1], c[2], c[0] / 64.0, down / 128.0] {
                l[10].extend(v.to_le_bytes());
            }
            l[10].extend([0; 24]);
        }
    }
    l[7][28..32].copy_from_slice(&2i32.to_le_bytes());
    file(&l)
}

#[test]
fn the_pictures_of_a_finished_level_lie_where_the_game_shows_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pak0.pk3");
    // One brown point.
    let mut tga = vec![0u8; 18];
    (tga[2], tga[12], tga[14], tga[16]) = (2, 1, 1, 24);
    tga.extend([20, 60, 120]);
    let script = b"textures/t/flame\n{\n\tcull none\n\t{\n\t\tmap textures/t/fire.tga\n\t\tblendFunc add\n\t}\n}\n";
    let bsp = painted();
    let files: [(&str, &[u8]); 4] = [
        ("maps/box.bsp", &bsp),
        ("textures/t/stone.tga", &tga),
        ("textures/t/fire.tga", &tga),
        ("scripts/t.shader", script),
    ];
    std::fs::write(&path, zipped(&files)).unwrap();
    let got = import(&path, None).unwrap();
    let l = &got.level;
    l.validate().unwrap();
    let names: Vec<&str> = l.materials.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["t/flame", "t/stone"]);
    assert_eq!(l.materials[0].see, See::Add);
    let pictures: Vec<&str> = got.pictures.keys().map(String::as_str).collect();
    assert_eq!(pictures, ["textures/t/fire.png", "textures/t/stone.png"]);

    // The place is nothing to see, and the flame nothing to bump into.
    let kinds: Vec<_> = l.pieces.iter().filter_map(|p| p.role()).collect();
    assert_eq!(kinds.len(), 3, "{:?}", l.pieces);
    let flame = l.pieces.iter().position(|p| p.role() == Some(Role::Deco));
    let flame = flame.expect("the flame is there");
    let built = build(l);
    assert!(built.light.contains(&flame));
    let names = crate::material::by_name(l);
    let solid = |i: usize| built.solids.iter().find(|s| s.piece == i).unwrap();
    let sides = crate::material::dress(l, &names, solid(flame));
    assert_eq!(sides.iter().map(|d| d.uv.len()).sum::<usize>(), 4);

    // The solid that is never seen looks like its neighbour.
    let unseen = l
        .pieces
        .iter()
        .find(|p| crate::geom::piece_bounds(l, p).unwrap().min.x == 2.0);
    let skins = unseen.unwrap().skins();
    assert_eq!(skins.len(), 1);
    assert_eq!((skins[0].material.as_str(), skins[0].to), ("t/stone", None));

    // On the floor, 2 m east is a picture further, and 4 m north another.
    let floor = l
        .pieces
        .iter()
        .position(|p| p.skins().iter().any(|s| s.to == Some([0.0, 1.0, 0.0])))
        .unwrap();
    let mut seen = 0;
    for d in crate::material::dress(l, &names, solid(floor)) {
        for ((p, n), uv) in d.mesh.positions.iter().zip(&d.mesh.normals).zip(&d.uv) {
            if n[1] > 0.9 {
                seen += 1;
                for off in [uv[0] - p[0] / 2.0, uv[1] + p[2] / 4.0] {
                    assert!((off - off.round()).abs() < 1e-3, "{p:?} {uv:?}");
                }
            }
        }
    }
    assert_eq!(seen, 4);
}

#[test]
fn lamps_come_along_with_their_colour_and_where_they_point() {
    let got = made_of(
        &[brush([-512, -512, -16], [512, 512, 0], "base/floor")],
        &[
            (
                "\"classname\" \"info_player_deathmatch\"\n\"origin\" \"0 0 40\"",
                String::new(),
            ),
            (
                "\"classname\" \"light\"\n\"origin\" \"64 0 128\"\n\"light\" \"100\"\n\"_color\" \"0.5 0.25 0\"",
                String::new(),
            ),
            (
                "\"classname\" \"light\"\n\"origin\" \"0 0 256\"\n\"target\" \"spot\"",
                String::new(),
            ),
            (
                "\"classname\" \"info_null\"\n\"targetname\" \"spot\"\n\"origin\" \"0 0 0\"",
                String::new(),
            ),
            (
                "\"classname\" \"light\"\n\"origin\" \"0 0 64\"\n\"light\" \"0\"",
                String::new(),
            ),
        ],
    );
    got.level.validate().unwrap();
    let lamps: Vec<&Lamp> = got
        .level
        .pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Lamp(l) => Some(l),
            _ => None,
        })
        .collect();
    assert_eq!(lamps.len(), 2, "one without strength gives no light");
    let bulb = lamps[0];
    assert_eq!((bulb.x, bulb.y, bulb.z), (2.0, 4.0, 0.0));
    assert_eq!((bulb.color, bulb.beam), ([1.0, 0.5, 0.0], 0.0));
    assert!((bulb.power - 11.49).abs() < 0.01, "{}", bulb.power);
    let spot = lamps[1];
    assert_eq!(spot.pitch, -90.0);
    // 64 units wide on each side, 256 away.
    assert!((spot.beam - 28.1).abs() < 0.1, "{}", spot.beam);
    assert!((spot.power - 34.47).abs() < 0.01, "{}", spot.power);
}
