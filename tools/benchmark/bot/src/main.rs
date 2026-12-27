mod common;
use common::Client;
use paper_protocol::packets::{common::ClientSettings, play, Packet};
use std::collections::HashSet;
use std::io::Write;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

fn say(s: &str) { println!("{s}"); std::io::stdout().flush().unwrap(); }

// bot gen|load PORT N VIEW SECS
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (mode, port, n, view, secs): (String, u16, usize, i32, u64) =
        (a[1].clone(), a[2].parse().unwrap(), a[3].parse().unwrap(), a[4].parse().unwrap(), a[5].parse().unwrap());
    let zone: f64 = a.get(6).map_or(0.0, |z| z.parse().unwrap());
    let barrier = Arc::new(Barrier::new(n + 1));
    let handles: Vec<_> = (0..n).map(|i| {
        let (mode, barrier) = (mode.clone(), barrier.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150 * i as u64));
            let mut s = ClientSettings::default();
            s.view_distance = view as i8;
            let mut c = Client::join_with(port, &format!("Bot{i}"), s);
            barrier.wait();
            if mode == "gen" { gen(&mut c, view, secs, zone) } else { load(&mut c, i, secs); None }
        })
    }).collect();
    barrier.wait();
    say("JOINED");
    let mut res = Vec::new();
    for h in handles { if let Some(r) = h.join().expect("bot died") { res.push(r); } }
    if mode == "gen" {
        let start = res.iter().map(|r| r.0).min().unwrap();
        let end = res.iter().map(|r| r.1).max().unwrap();
        let total: usize = res.iter().map(|r| r.2).sum();
        let per: Vec<String> = res.iter().map(|r| format!("{}:{:.2}", r.2, (r.1 - r.0).as_secs_f64())).collect();
        say(&format!("GEN {total} {:.3} {}", (end - start).as_secs_f64(), per.join(",")));
    } else { say("END"); }
}

fn gen(c: &mut Client, view: i32, secs: u64, zone: f64) -> Option<(Instant, Instant, usize)> {
    let limit = Instant::now() + Duration::from_secs(secs);
    let mut start: Option<(Instant, i32, i32)> = None;
    let mut last = Instant::now();
    let mut seen = HashSet::new();
    while Instant::now() < limit {
        let p = c.next_packet(Duration::from_millis(200));
        if let Some((id, f)) = p {
            if id == play::PlayerPosition::ID && start.is_none() && (c.position.2 - zone).abs() < 2.0 {
                start = Some((Instant::now(), (c.position.0 / 16.0).floor() as i32, (c.position.2 / 16.0).floor() as i32));
                last = Instant::now();
            } else if id == play::LevelChunkWithLight::ID {
                if let Some((_, cx, cz)) = start {
                    let o = f.iter().position(|b| b & 0x80 == 0).unwrap() + 1;
                    let x = i32::from_be_bytes(f[o..o + 4].try_into().unwrap());
                    let z = i32::from_be_bytes(f[o + 4..o + 8].try_into().unwrap());
                    if (x - cx).abs() <= view + 2 && (z - cz).abs() <= view + 2 && seen.insert((x, z)) { last = Instant::now(); }
                }
            }
        }
        if start.is_some() && !seen.is_empty() && last.elapsed() > Duration::from_secs(8) { break; }
    }
    let (s, _, _) = start.expect("teleported");
    Some((s, last, seen.len()))
}

fn load(c: &mut Client, i: usize, secs: u64) {
    let limit = Instant::now() + Duration::from_secs(secs);
    let mut base: Option<(f64, f64, f64)> = None;
    let mut angle = i as f64;
    let mut next = Instant::now();
    while Instant::now() < limit {
        let wait = next.saturating_duration_since(Instant::now());
        if let Some((id, _)) = c.next_packet(wait) {
            if id == play::PlayerPosition::ID && base.is_none() && (c.position.1 - 160.0).abs() < 1.0 && c.position.0.abs() < 60.0 { base = Some(c.position); }
        }
        if Instant::now() >= next {
            next += Duration::from_millis(50);
            if let Some((x, y, z)) = base {
                // From the base outwards to a circle of 40 blocks, 8 blocks a second.
                let (px, _, pz) = c.position;
                angle += 0.01;
                let (tx, tz) = (x + 40.0 * angle.cos(), z + 40.0 * angle.sin());
                let d = ((tx - px).powi(2) + (tz - pz).powi(2)).sqrt().max(0.001);
                let k = (0.4 / d).min(1.0);
                c.move_to(px + (tx - px) * k, y, pz + (tz - pz) * k);
            }
        }
    }
}
