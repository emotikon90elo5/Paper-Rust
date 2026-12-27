//! The items inside an item (a bundle's contents, a loaded crossbow's projectiles) as the
//! plugin host sees them: item values of their own, beside the component's raw bytes. Their
//! encoding has no lengths, so the host cannot tell the components in them apart.

use super::api::{item_value, slot_from};
use anyhow::Result;
use paper_bridge::Value;
use paper_compat::components::{read_templates, write_templates};
use paper_protocol::types::Slot;
use std::collections::BTreeMap;

/// The components holding items, and their field in an item value.
const NESTED: [(&str, &str); 2] = [("minecraft:bundle_contents", "bundle"), ("minecraft:charged_projectiles", "projectiles")];

/// Describes the items of component `name` in `out`, if it holds any that can be read.
pub(super) fn describe(name: &str, data: &[u8], out: &mut Value) {
    let Some((_, field)) = NESTED.iter().find(|(n, _)| *n == name) else { return };
    let Ok(stacks) = read_templates(data) else { return };
    out.set(field, Value::List(stacks.into_iter().map(|s| item_value(&Slot(Some(s)))).collect()));
}

/// The inverse of [`describe`]: items given as values are encoded, unless the component's
/// bytes already hold the same items.
pub(super) fn encode(value: &Value, added: &mut BTreeMap<i32, Vec<u8>>) -> Result<()> {
    for (name, field) in NESTED {
        let Some(items) = value.list(field) else { continue };
        let Some(id) = paper_data::registries::id("minecraft:data_component_type", name) else { continue };
        let mut stacks = Vec::with_capacity(items.len());
        for item in items {
            stacks.extend(slot_from(item)?.0);
        }
        if added.get(&(id as i32)).and_then(|data| read_templates(data).ok()).as_ref() != Some(&stacks) {
            added.insert(id as i32, write_templates(&stacks));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_bridge::bmap;
    use paper_data::items;
    use paper_protocol::codec::WriteExt;
    use paper_protocol::text::Component;
    use paper_protocol::types::ItemStack;

    fn item(name: &str) -> i32 {
        items::id(name).unwrap() as i32
    }

    fn component(name: &str) -> i32 {
        paper_data::registries::id("minecraft:data_component_type", name).unwrap() as i32
    }

    /// A bundle holding a bundle holding a named diamond.
    fn bundle() -> Slot {
        let mut gem = ItemStack::new(item("minecraft:diamond"), 5);
        let mut name = Vec::new();
        name.put_component(&Component::text("Gem"));
        gem.added.push((component("minecraft:custom_name"), name));
        let mut inner = ItemStack::new(item("minecraft:bundle"), 1);
        inner.added.push((component("minecraft:bundle_contents"), write_templates(&[gem])));
        let mut outer = ItemStack::new(item("minecraft:bundle"), 1);
        outer.added.push((component("minecraft:bundle_contents"), write_templates(&[inner])));
        Slot(Some(outer))
    }

    #[test]
    fn nested_items_go_to_the_host_and_back() {
        let slot = bundle();
        let value = item_value(&slot);
        let inner = &value.list("bundle").expect("the items are described")[0];
        assert!(inner.list("bundle").unwrap()[0].str("name").is_some_and(|n| n.contains("Gem")), "{value:?}");
        assert_eq!(slot_from(&value).unwrap(), slot, "unchanged stacks keep their exact bytes");
    }

    #[test]
    fn items_given_as_values_are_encoded() {
        let arrow = bmap! { "item" => "minecraft:arrow", "count" => 2 };
        let value = bmap! { "item" => "minecraft:crossbow", "count" => 1, "projectiles" => Value::List(vec![arrow]) };
        let stack = slot_from(&value).unwrap().0.unwrap();
        assert_eq!(stack.added, [(component("minecraft:charged_projectiles"), write_templates(&[ItemStack::new(item("minecraft:arrow"), 2)]))]);
    }

    #[test]
    fn unreadable_items_are_passed_on_undescribed() {
        let mut stack = ItemStack::new(item("minecraft:bundle"), 1);
        stack.added.push((component("minecraft:bundle_contents"), vec![1, 99]));
        let slot = Slot(Some(stack));
        let value = item_value(&slot);
        assert!(value.list("bundle").is_none());
        assert_eq!(slot_from(&value).unwrap(), slot);
    }

    #[test]
    fn items_nested_too_deep_are_not_walked() {
        let mut stack = ItemStack::new(item("minecraft:stone"), 1);
        for _ in 0..1000 {
            let mut outer = ItemStack::new(item("minecraft:bundle"), 1);
            outer.added.push((component("minecraft:bundle_contents"), write_templates(&[stack])));
            stack = outer;
        }
        assert!(read_templates(&stack.added[0].1).is_err());
    }
}
