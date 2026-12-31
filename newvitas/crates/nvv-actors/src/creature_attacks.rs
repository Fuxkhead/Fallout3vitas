//! Bind grounded creature attacks to the skeletons used by the cooked actors.

use crate::{short_hash, Out};
use std::collections::{BTreeMap, BTreeSet};

/// The gun types' clip prefixes, and the attacks a gun has, the plainest first.
const GUN_TYPES: [&str; 7] = ["1hp", "2hr", "2ha", "2hh", "2hl", "1md", "1gt"];
const GUN_ATTACKS: [&str; 9] = ["attackright", "attackspin", "attackloop", "attackspin2", "attackleft", "attack3", "attack4", "attack5", "attack6"];

/// People's run [observed in the original: NVForever `fnv_ai::NPC_RUN`].
const PERSON_RUN: f32 = 344.0;

/// The ground the first of `files` in `folder` covers in a second by its accumulation root,
/// which moves the actor in the original (NVForever actors.md §8.10).
fn ground_speed(out: &mut Out, folder: &str, files: &[&str]) -> Option<f32> {
    files.iter().find_map(|f| {
        let bytes = out.vfs.read(&format!("{folder}\\{f}"))?;
        let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
        let seq = fnv_nif::anim::sequences(&file, &dec).into_iter().next()?;
        Some(fnv_actor::locomotion::root_motion(&seq).speed()).filter(|s| *s > 20.0)
    })
}

/// The first of `files` in `folder` (each also looked for under `locomotion\`), its path.
fn found(assets: &BTreeSet<&str>, folder: &str, files: &[&str]) -> Option<String> {
    files.iter().flat_map(|f| [format!("{folder}\\locomotion\\{f}"), format!("{folder}\\{f}")]).find(|p| assets.contains(p.as_str()))
}

/// The priority each bone of `skeleton` has in the clip at `path`: where two clips move a
/// bone, the one that gives it the higher priority does (NVForever actors.md §8.10).
fn priorities(out: &mut Out, path: &str, skeleton: &nvv_mesh::actor::Skeleton) -> BTreeMap<usize, i64> {
    let read = |out: &mut Out| {
        let bytes = out.vfs.read(path)?;
        let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
        let seq = fnv_nif::anim::sequences(&file, &dec).into_iter().next()?;
        Some(seq.tracks.iter().filter(|t| matches!(t.data, fnv_nif::anim::TrackData::Transform(_))).filter_map(|t| Some((*skeleton.by_name.get(t.node_name.as_ref()?)?, t.priority.unwrap_or(0)))).collect())
    };
    read(out).unwrap_or_default()
}

/// The bones `clip` moves over the run (`legs`), as the catalogue has them: `b=*` when it is
/// all of the run's, else their numbers. The legs of a mirelurk's swing are the run's while it
/// runs; those of its power attack its own.
fn over(clip: &BTreeMap<usize, i64>, legs: &BTreeMap<usize, i64>) -> String {
    let wins: Vec<usize> = clip.iter().filter(|(b, p)| legs.get(b).is_none_or(|l| *p > l)).map(|(b, _)| *b).collect();
    if legs.keys().all(|b| wins.contains(b)) {
        return "b=*".into();
    }
    format!("b={}", wins.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(","))
}

/// A rig's run: the speed of the run clip the Vita plays (`Out::run`'s choice), and the
/// speed it fights at: people's own, a creature's by its alert stance's run (`h2h`: the dog,
/// the mirelurk king) where its folder has one, else by that run clip.
fn pace(out: &mut Out, folder: &str, person: bool) -> Option<(f32, f32)> {
    const RUN: [&str; 6] = ["locomotion\\male\\mtfastforward.kf", "locomotion\\mtfastforward.kf", "mtfastforward.kf", "locomotion\\male\\mtforward.kf", "locomotion\\mtforward.kf", "mtforward.kf"];
    let clip = ground_speed(out, folder, &RUN)?;
    let fight = if person { PERSON_RUN } else { ground_speed(out, folder, &["locomotion\\h2hfastforward.kf", "h2hfastforward.kf"]).unwrap_or(clip) };
    Some((clip, fight))
}

pub fn cook(out: &mut Out) -> std::io::Result<(usize, usize)> {
    let actors = out.dir.join(nvv_cooked::actors::ACTOR_DIR);
    let roster = std::fs::read_to_string(actors.join("actors.txt"))?;
    let skeletons: BTreeSet<_> = roster.lines().filter_map(|line| line.split_whitespace().nth(9)).collect();
    let assets = out.vfs.list("meshes\\");
    let mut by_folder = BTreeMap::new();
    for path in &assets {
        let Some((folder, name)) = path.rsplit_once('\\') else { continue };
        if !name.ends_with(".nif") || !name.starts_with("skeleton") {
            continue;
        }
        let id = format!("{}.nvb", short_hash(path));
        if skeletons.contains(id.as_str()) {
            by_folder.entry(folder).or_insert_with(Vec::new).push((id, path));
        }
    }
    let known: BTreeSet<&str> = assets.iter().map(String::as_str).collect();
    let mut catalog = String::new();
    let (mut rigs, mut clips) = (0, 0);
    let (mut stances, mut swimmers) = (0, 0);
    for (folder, skeleton_paths) in by_folder {
        // People's rigs live under `meshes\characters\`, and used to be skipped here, so every
        // Raider, Talon merc and Enclave soldier stood still in a fist fight: 3,776 of the 4,160
        // placed actors with no attack clip were on the one `_male` skeleton (2026-12-24). Their
        // unarmed strikes belong in this catalogue. Their *armed* swings do not: those already
        // come from the weapon path in `arms.rs`, which reads the weapon's own animation type,
        // and cooking `1hmattack*` here as well would give the fight two sources for one swing.
        let unarmed_only = folder.contains("\\characters\\");
        let prefix = format!("{folder}\\");
        let mut candidates = BTreeMap::new();
        let mut weapon_candidates = BTreeMap::new();
        // A creature's own clips with a gun (a Protectron's `1hpaim`, `1hpattackright`; a
        // Mister Gutsy's `2hlattackspin`), by weapon type: how it holds it and fires. The
        // human ones, retargeted, stood a Protectron like a man with a pistol (2026-12-24).
        let mut gun_clips: BTreeMap<(&str, &str), (usize, &str, &String)> = BTreeMap::new();
        // Its firing clips by their own names (a minigun's `attackspin`, a gatling laser's
        // `attackspin2`), and how it takes the weapon up, puts it away and carries it.
        let mut held_clips: BTreeMap<(&str, &str), (&str, &String)> = BTreeMap::new();
        for path in &assets {
            let Some(rest) = path.strip_prefix(&prefix) else { continue };
            let name = rest.strip_prefix("specialanims\\").unwrap_or(rest);
            let Some(stem) = name.strip_suffix(".kf").filter(|n| !n.contains('\\')) else { continue };
            // A creature's own swings with a held melee weapon (`1hmattack*`, `2hmattack*`:
            // the Capital Wasteland's super mutants with their sledgehammers and boards),
            // listed as `w:<type>` and played in place of the human clip retargeted, which
            // swung a mutant's arms on a man's timing and shape (2026-12-10).
            if let Some((wtype, group)) = ["1hm", "2hm"].iter().find_map(|w| stem.strip_prefix(&format!("{w}attack")).map(|g| (*w, g))) {
                if group.contains("power") || ["up", "down", "is"].iter().any(|suffix| group.ends_with(suffix)) || group.ends_with("up_a") || group.ends_with("down_a") || group.ends_with("up_b") || group.ends_with("down_b") {
                    continue;
                }
                if !unarmed_only {
                    weapon_candidates.entry(name).or_insert((path, wtype));
                }
                continue;
            }
            // How it takes up a weapon of any kind, puts it away and carries it.
            if let Some((wtype, group)) = GUN_TYPES.iter().chain(["1hm", "2hm"].iter()).find_map(|w| stem.strip_prefix(w).map(|g| (*w, g))).filter(|(_, g)| !unarmed_only && matches!(*g, "equip" | "unequip" | "holster")) {
                held_clips.entry((wtype, group)).or_insert((name, path));
                continue;
            }
            if let Some((wtype, group)) = GUN_TYPES.iter().find_map(|w| stem.strip_prefix(w).map(|g| (*w, g))) {
                if !unarmed_only && GUN_ATTACKS.contains(&group) {
                    held_clips.entry((wtype, group)).or_insert((name, path));
                }
                let found = if group == "aim" { Some(("aim", 0)) } else { GUN_ATTACKS.iter().position(|a| *a == group).map(|k| ("attack", k)) };
                if let Some((kind, rank)) = found.filter(|_| !unarmed_only) {
                    let e = gun_clips.entry((wtype, kind)).or_insert((rank, name, path));
                    if rank < e.0 {
                        *e = (rank, name, path);
                    }
                }
                continue;
            }
            let Some(group) = stem.strip_prefix("h2hattack").or_else(|| stem.strip_prefix("attack")) else { continue };
            // Forward power clips need root motion. Standing power attacks can use the
            // same grounded movement and blocking as an ordinary bite or swipe.
            let power = group == "power";
            if !power && (group.contains("power") || ["up", "down", "is"].iter().any(|suffix| group.ends_with(suffix))) {
                continue;
            }
            candidates.entry(name).or_insert((path, power));
        }
        let speeds = pace(out, folder, unarmed_only);
        match speeds {
            Some((clip, fight)) => println!("{folder}: runs at {fight:.0} units a second in a fight (its run clip covers {clip:.0})"),
            None => println!("{folder}: no run clip that moves it; it fights at the old speed"),
        }
        // Its walk's own speed: what it moves at calm. Every creature strolled at a person's 85
        // units a second, a Protectron (25) more than three times too fast (2026-12-25).
        let walk_file = (!unarmed_only).then(|| found(&known, folder, &["mtforward.kf", "mtfoward.kf", "forward.kf"])).flatten();
        let walk_speed = walk_file.as_deref().and_then(|p| p.rsplit_once('\\')).and_then(|(d, f)| ground_speed(out, d, &[f])).unwrap_or(0.0);
        let run_file = found(&known, folder, &["mtfastforward.kf", "mtfastfoward.kf"]).or_else(|| walk_file.clone());
        // A creature with a movement set of its own for a fight (the dog, the mirelurk king)
        // has that for its alert look and no stance over it (NVForever creature_stance.rs).
        let alert_set = found(&known, folder, &["h2hforward.kf", "h2hfastforward.kf"]).is_some();
        for (id, path) in skeleton_paths {
            if let Some((clip, fight)) = speeds {
                catalog.push_str(&format!("{id} - 1 1 p:{clip:.1}:{fight:.1}:{}:{walk_speed:.1} run\n", if unarmed_only { "n" } else { "c" }));
            }
            let Some(bytes) = out.vfs.read(path) else { continue };
            let Ok(skeleton) = crate::skeleton(&bytes, &out.schema) else { continue };
            let before = clips;
            let legs = run_file.as_deref().filter(|_| !unarmed_only).map(|p| priorities(out, p, &skeleton)).unwrap_or_default();
            // How it stands in a fight, turns where it stands, and swims.
            if !unarmed_only {
                let mut line = |out: &mut Out, kind: &str, files: &[&str], bones: bool| -> bool {
                    let Some(p) = found(&known, folder, files) else { return false };
                    let Some(clip) = out.clip(folder, &format!("creature:{id}:{kind}"), std::slice::from_ref(&p), &skeleton) else { return false };
                    let len = out.clip_keys[&clip].0.max(0.01);
                    let mask = if bones { format!(" {}", over(&priorities(out, &p, &skeleton), &legs)) } else { String::new() };
                    catalog.push_str(&format!("{id} {clip} {len:.4} {len:.4} {kind} {}{mask}\n", p.rsplit('\\').next().unwrap_or("-")));
                    true
                };
                if !alert_set && line(out, "s:aim", &["h2haim.kf"], true) {
                    line(out, "s:equip", &["h2hequip.kf"], true);
                    line(out, "s:unequip", &["h2hunequip.kf", "h2hholster.kf"], true);
                    stances += 1;
                }
                line(out, "m:walk", &["mtforward.kf", "mtfoward.kf"], false);
                line(out, "m:turnleft", &["mtturnleft.kf"], false);
                line(out, "m:turnright", &["mtturnright.kf"], false);
                if line(out, "m:swim", &["swimmtidle.kf", "swimidle.kf"], false) {
                    line(out, "m:swimwalk", &["swimmtforward.kf", "swimforward.kf"], false);
                    line(out, "m:swimrun", &["swimmtfastforward.kf", "swimfastforward.kf"], false);
                    swimmers += 1;
                }
            }
            for (name, (path, power)) in &candidates {
                let Some(clip) = out.clip(folder, &format!("creature:{id}:{name}"), std::slice::from_ref(*path), &skeleton) else { continue };
                let (len, keys) = &out.clip_keys[&clip];
                let hit = keys.iter().find_map(|(t, key)| {
                    key.lines().any(|line| line.trim().eq_ignore_ascii_case("hit")).then_some(*t)
                });
                let Some(hit) = hit.filter(|t| *t > 0.0 && *t <= *len) else { continue };
                let (len, kind) = (*len, if *power { "power" } else { "strike" });
                let mask = if unarmed_only { String::new() } else { format!(" {}", over(&priorities(out, path, &skeleton), &legs)) };
                catalog.push_str(&format!("{id} {clip} {len:.4} {hit:.4} {kind} {name}{mask}\n"));
                clips += 1;
            }
            for (name, (path, wtype)) in &weapon_candidates {
                let Some(clip) = out.clip(folder, &format!("creature:{id}:{name}"), std::slice::from_ref(*path), &skeleton) else { continue };
                let (len, keys) = &out.clip_keys[&clip];
                let hit = keys.iter().find_map(|(t, key)| key.lines().any(|line| line.trim().eq_ignore_ascii_case("hit")).then_some(*t));
                let Some(hit) = hit.filter(|t| *t > 0.0 && *t <= *len) else { continue };
                catalog.push_str(&format!("{id} {clip} {len:.4} {hit:.4} w:{wtype} {name}\n"));
                clips += 1;
            }
            for ((wtype, kind), (_, name, path)) in &gun_clips {
                let Some(clip) = out.clip(folder, &format!("creature:{id}:{name}"), std::slice::from_ref(*path), &skeleton) else { continue };
                let len = out.clip_keys[&clip].0;
                if len > 0.0 {
                    catalog.push_str(&format!("{id} {clip} {len:.4} {len:.4} g:{wtype}:{kind} {name}\n"));
                    clips += 1;
                }
            }
            // Its throw, and when the bomb leaves its hand (`Release`).
            let throw = format!("{folder}\\1gtattackthrow.kf");
            if !unarmed_only && known.contains(throw.as_str()) {
                if let Some(clip) = out.clip(folder, &format!("creature:{id}:1gtattackthrow.kf"), std::slice::from_ref(&throw), &skeleton) {
                    let (len, keys) = &out.clip_keys[&clip];
                    let go = keys.iter().find(|(_, k)| k.lines().any(|l| l.trim().eq_ignore_ascii_case("release"))).map_or(len * 0.35, |k| k.0);
                    if *len > 0.0 && go > 0.0 && go <= *len {
                        catalog.push_str(&format!("{id} {clip} {len:.4} {go:.4} t:1gt 1gtattackthrow.kf\n"));
                        clips += 1;
                    }
                }
            }
            for ((wtype, group), (name, path)) in &held_clips {
                let Some(clip) = out.clip(folder, &format!("creature:{id}:{name}"), std::slice::from_ref(*path), &skeleton) else { continue };
                let len = out.clip_keys[&clip].0;
                let more = match *group {
                    "holster" => match out.hung_on(&clip) {
                        Some(bone) => format!(" on={}", bone.replace(' ', "_")),
                        None => continue,
                    },
                    "equip" | "unequip" => String::new(),
                    _ => out.fire_round(&clip).map_or(String::new(), |(from, to)| format!(" round={from:.4}:{to:.4}")),
                };
                if len > 0.0 {
                    catalog.push_str(&format!("{id} {clip} {len:.4} {len:.4} h:{wtype}:{group} {name}{more}\n"));
                }
            }
            rigs += usize::from(clips != before);
            if unarmed_only {
                eprintln!("creature attacks: {folder}: {} unarmed clips in the folder, {} cooked with an impact key", candidates.len(), clips - before);
            }
        }
    }
    println!("creature stances: {stances} rigs raise their guard in a fight, {swimmers} swim");
    std::fs::write(actors.join("creature_attacks.txt"), catalog)?;
    Ok((rigs, clips))
}
