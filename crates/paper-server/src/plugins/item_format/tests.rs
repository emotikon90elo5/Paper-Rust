//! Against vanilla 26.3's own codecs. Each line of the test data is a stack as
//! `ItemStack.STREAM_CODEC` wrote it (hex) and as `ItemStack.CODEC` wrote it (SNBT), made
//! with a harness that runs the server jar's classes: hand-written samples of every
//! component, and every component value of every item's defaults (put on a stick).

use super::*;
use std::io::Read;

fn hex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

fn check(lines: &str) -> usize {
    let mut failures = Vec::new();
    let mut count = 0;
    for line in lines.lines() {
        let (bytes, text) = line.split_once('\t').unwrap();
        let bytes = hex(bytes);
        let mut r = Reader::new(&bytes);
        let stack = paper_compat::components::read_slot(&mut r).unwrap().unwrap();
        assert!(r.is_empty(), "{text}");
        count += 1;
        let expected = snbt::parse(text).unwrap();
        let ours = Tag::Compound(stack::to_nbt(&Ctx::new(false), &stack, true).unwrap());
        if ours != expected {
            failures.push(format!("to NBT:\n  vanilla {text}\n  ours    {}", snbt::print(&ours)));
            continue;
        }
        if snbt::print(&ours) != text {
            failures.push(format!("printing:\n  vanilla {text}\n  ours    {}", snbt::print(&ours)));
        }
        match stack::from_nbt(&Ctx::new(true), expected.as_compound().unwrap()) {
            // Vanilla's maps keep no order, so compare what the bytes mean.
            Ok(back) => {
                let again = Tag::Compound(stack::to_nbt(&Ctx::new(false), &back, true).unwrap());
                if again != expected {
                    failures.push(format!("from NBT:\n  vanilla {text}\n  ours    {}", snbt::print(&again)));
                }
                let size = |s: &ItemStack| s.added.iter().map(|(_, d)| d.len()).sum::<usize>();
                if size(&back) != size(&stack) {
                    failures.push(format!("bytes: {text}\n  vanilla {:?}\n  ours    {:?}", stack.added, back.added));
                }
            }
            Err(e) => failures.push(format!("from NBT: {e:#}\n  {text}")),
        }
    }
    assert!(failures.is_empty(), "{} of {count} differ:\n{}", failures.len(), failures.iter().take(30).cloned().collect::<Vec<_>>().join("\n"));
    count
}

#[test]
fn samples_of_every_component_match_vanilla() {
    assert!(check(include_str!("testdata/samples.tsv")) > 150);
}

#[test]
fn every_default_component_matches_vanilla() {
    let mut text = String::new();
    flate2::read::GzDecoder::new(&include_bytes!("testdata/defaults.tsv.gz")[..]).read_to_string(&mut text).unwrap();
    assert!(check(&text) > 3000);
}
