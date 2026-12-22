//! Export to glTF binary (`.glb`), which Unreal, Unity, Godot and Blender
//! all read. Every piece with shapes becomes one named mesh, coloured by
//! role; markers and notes become empty named objects at their place.
//! Each object's glTF "extras" carry what Blockout knows about it (kind,
//! role, marker type, note text), so an engine import script can turn
//! markers into spawn points and so on.

use anyhow::Result;
use serde_json::{Value, json};

use crate::geom::{Mesh, build};
use crate::level::{Level, Piece};

/// The level as a `.glb` file's bytes.
pub fn export_glb(level: &Level) -> Result<Vec<u8>> {
    let built = build(level);
    let mut bin: Vec<u8> = Vec::new();
    let mut accessors = Vec::new();
    let mut views = Vec::new();
    let mut meshes = Vec::new();
    let mut materials = Vec::new();
    let mut material_of_role = std::collections::HashMap::new();
    let mut nodes = Vec::new();

    let mut push_view = |bin: &mut Vec<u8>, bytes: &[u8], target: u32| -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let offset = bin.len();
        bin.extend_from_slice(bytes);
        views.push(json!({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": bytes.len(),
            "target": target,
        }));
        views.len() - 1
    };

    for (i, piece) in level.pieces.iter().enumerate() {
        let solids: Vec<_> = built.solids.iter().filter(|s| s.piece == i).collect();
        let mut extras = json!({ "kind": piece.kind() });
        match piece {
            Piece::Marker(m) => {
                extras["marker"] = json!(m.marker.name());
                extras["facing"] = json!(m.facing);
                let (s, c) = ((-m.facing.to_radians()) / 2.0).sin_cos();
                nodes.push(json!({
                    "name": m.name,
                    "translation": [m.x, m.y, m.z],
                    "rotation": [0.0, s, 0.0, c],
                    "extras": extras,
                }));
                continue;
            }
            Piece::Lamp(l) => {
                extras["color"] = json!(l.color);
                extras["power"] = json!(l.power);
                extras["beam"] = json!(l.beam);
                extras["direction"] = json!(l.direction().to_array());
                nodes.push(json!({
                    "name": l.name,
                    "translation": [l.x, l.y, l.z],
                    "extras": extras,
                }));
                continue;
            }
            Piece::Note(n) => {
                extras["text"] = json!(n.text);
                extras["author"] = json!(n.author);
                nodes.push(json!({
                    "name": n.name,
                    "translation": [n.x, n.y, n.z],
                    "extras": extras,
                }));
                continue;
            }
            Piece::JumpPad(p) => {
                extras["size"] = json!([p.w, p.h, p.d]);
                extras["to"] = json!([p.to_x, p.to_y, p.to_z]);
                extras["velocity"] = json!(p.launch(level.player.gravity).0.to_array());
                nodes.push(json!({
                    "name": p.name,
                    "translation": [p.x, p.y, p.z],
                    "extras": extras,
                }));
                continue;
            }
            Piece::Teleporter(p) => {
                extras["size"] = json!([p.w, p.h, p.d]);
                extras["to"] = json!([p.to_x, p.to_y, p.to_z]);
                extras["facing"] = json!(p.facing);
                nodes.push(json!({
                    "name": p.name,
                    "translation": [p.x, p.y, p.z],
                    "extras": extras,
                }));
                continue;
            }
            Piece::Lift(p) => {
                extras["to"] = json!([p.to_x, p.to_y, p.to_z]);
                extras["seconds"] = json!(p.seconds);
                extras["wait"] = json!(p.wait);
            }
            _ => {}
        }
        if solids.is_empty() {
            continue;
        }
        let mut primitives = Vec::new();
        // One primitive per role, so each gets its material.
        let mut roles: Vec<crate::level::Role> = solids.iter().map(|s| s.role).collect();
        roles.dedup();
        roles.sort_by_key(|r| r.name());
        roles.dedup();
        for role in roles {
            let mut mesh = Mesh::default();
            for s in solids.iter().filter(|s| s.role == role) {
                s.shape.mesh(&mut mesh);
            }
            let material = *material_of_role.entry(role).or_insert_with(|| {
                let c = role.color().map(srgb_to_linear);
                let alpha = if role.see_through() { 0.35 } else { 1.0 };
                let mut m = json!({
                    "name": role.name(),
                    "pbrMetallicRoughness": {
                        "baseColorFactor": [c[0], c[1], c[2], alpha],
                        "metallicFactor": 0.0,
                        "roughnessFactor": 0.9,
                    },
                });
                if alpha < 1.0 {
                    m["alphaMode"] = json!("BLEND");
                }
                materials.push(m);
                materials.len() - 1
            });
            let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
            for p in &mesh.positions {
                for k in 0..3 {
                    min[k] = min[k].min(p[k]);
                    max[k] = max[k].max(p[k]);
                }
            }
            let pos: Vec<u8> = mesh
                .positions
                .iter()
                .flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes()))
                .collect();
            let nrm: Vec<u8> = mesh
                .normals
                .iter()
                .flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes()))
                .collect();
            let idx: Vec<u8> = mesh.indices.iter().flat_map(|v| v.to_le_bytes()).collect();
            let vp = push_view(&mut bin, &pos, 34962);
            let vn = push_view(&mut bin, &nrm, 34962);
            let vi = push_view(&mut bin, &idx, 34963);
            accessors.push(json!({
                "bufferView": vp, "componentType": 5126, "count": mesh.positions.len(),
                "type": "VEC3", "min": min, "max": max,
            }));
            let ap = accessors.len() - 1;
            accessors.push(json!({
                "bufferView": vn, "componentType": 5126, "count": mesh.normals.len(), "type": "VEC3",
            }));
            let an = accessors.len() - 1;
            accessors.push(json!({
                "bufferView": vi, "componentType": 5125, "count": mesh.indices.len(), "type": "SCALAR",
            }));
            let ai = accessors.len() - 1;
            primitives.push(json!({
                "attributes": { "POSITION": ap, "NORMAL": an },
                "indices": ai,
                "material": material,
            }));
        }
        if let Some(r) = piece.role() {
            extras["role"] = json!(r.name());
        }
        meshes.push(json!({ "name": piece.name(), "primitives": primitives }));
        nodes.push(json!({
            "name": piece.name(),
            "mesh": meshes.len() - 1,
            "extras": extras,
        }));
    }

    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let node_ids: Vec<usize> = (0..nodes.len()).collect();
    let mut doc = json!({
        "asset": { "version": "2.0", "generator": format!("Blockout {}", env!("CARGO_PKG_VERSION")) },
        "scene": 0,
        "scenes": [{ "name": level.name, "nodes": node_ids, "extras": {
            "player": level.player, "grid": level.grid,
        } }],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{ "byteLength": bin.len() }],
    });
    if meshes_empty(&doc) {
        // glTF wants no empty arrays.
        for key in ["meshes", "materials", "accessors", "bufferViews", "buffers"] {
            doc.as_object_mut().unwrap().remove(key);
        }
    }
    let mut json_bytes = serde_json::to_vec(&doc)?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let has_bin = !bin.is_empty();
    let total = 12 + 8 + json_bytes.len() + if has_bin { 8 + bin.len() } else { 0 };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    if has_bin {
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&bin);
    }
    Ok(out)
}

fn meshes_empty(doc: &Value) -> bool {
    doc["meshes"].as_array().is_none_or(|a| a.is_empty())
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::{Marker, Preset, Room};

    #[test]
    fn the_export_is_a_glb_with_a_node_per_piece() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "hall".into(),
            ..Room::default()
        }));
        l.pieces.push(Piece::Marker(Marker {
            name: "start".into(),
            ..Marker::default()
        }));
        let glb = export_glb(&l).unwrap();
        assert_eq!(&glb[0..4], b"glTF");
        let total = u32::from_le_bytes(glb[8..12].try_into().unwrap()) as usize;
        assert_eq!(total, glb.len());
        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let doc: Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
        let names: Vec<&str> = doc["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["hall", "start"]);
        assert_eq!(doc["nodes"][1]["extras"]["marker"], "start");
    }
}
