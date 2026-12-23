//! Exercise the binary-store path without any vendor files or installed app.
use super::*;
use crate::bindings::Step;
use objc2_core_data::{
    NSAttributeDescription, NSAttributeType as Kind, NSEntityDescription as Entity,
    NSPropertyDescription as Property, NSRelationshipDescription as Relation,
};
use objc2_foundation::NSArray;

fn entity(name: &NSString) -> Retained<Entity> {
    // SAFETY: create an ordinary managed entity before setting its properties.
    unsafe {
        let item = Entity::new();
        item.setName(Some(name));
        item.setManagedObjectClassName(Some(ns_string!("NSManagedObject")));
        item
    }
}

fn attribute(name: &NSString, kind: Kind) -> Retained<Property> {
    // SAFETY: this test owns the new unattached attribute.
    unsafe {
        let field = NSAttributeDescription::new();
        field.setName(name);
        field.setAttributeType(kind);
        field.setOptional(true);
        field.into_super()
    }
}

fn relation(name: &NSString, target: &Entity, max: usize) -> Retained<Relation> {
    // SAFETY: create one side of a to-many / to-one relationship in this model.
    unsafe {
        let field = Relation::new();
        field.setName(name);
        field.setDestinationEntity(Some(target));
        field.setOptional(true);
        field.setMinCount(0);
        field.setMaxCount(max);
        field
    }
}

fn fixture_model() -> Retained<NSManagedObjectModel> {
    let user = entity(ns_string!("User"));
    let item = entity(ns_string!("Macro"));
    let event = entity(ns_string!("Event"));
    let macros = relation(ns_string!("macro"), &item, 0);
    let events = relation(ns_string!("event"), &event, 0);
    let owner = relation(ns_string!("user"), &user, 1);
    let parent = relation(ns_string!("macro"), &item, 1);
    let sequence = || attribute(ns_string!("Sequence"), Kind::Integer64AttributeType);
    // SAFETY: all properties are unique, unattached and target this test model.
    unsafe {
        macros.setInverseRelationship(Some(&owner));
        owner.setInverseRelationship(Some(&macros));
        events.setInverseRelationship(Some(&parent));
        parent.setInverseRelationship(Some(&events));
        user.setProperties(&NSArray::from_retained_slice(&[
            attribute(ns_string!("IsActive"), Kind::BooleanAttributeType),
            macros.into_super(),
        ]));
        item.setProperties(&NSArray::from_retained_slice(&[
            attribute(ns_string!("MacroName"), Kind::StringAttributeType),
            sequence(),
            owner.into_super(),
            events.into_super(),
        ]));
        event.setProperties(&NSArray::from_retained_slice(&[
            attribute(ns_string!("EventID"), Kind::StringAttributeType),
            attribute(ns_string!("HID"), Kind::Integer64AttributeType),
            attribute(ns_string!("State"), Kind::BooleanAttributeType),
            attribute(ns_string!("Delay"), Kind::Integer32AttributeType),
            attribute(ns_string!("Button"), Kind::Integer16AttributeType),
            sequence(),
            parent.into_super(),
        ]));
        let model = NSManagedObjectModel::new();
        model.setEntities(&NSArray::from_retained_slice(&[user, item, event]));
        model
    }
}

fn populate(context: &NSManagedObjectContext, second_active: bool) -> Result<()> {
    // SAFETY: this callback runs solely on the test context's private queue.
    // The fields, types and inverse relationships match fixture_model.
    unsafe {
        let insert = |entity: &NSString| {
            Entity::insertNewObjectForEntityForName_inManagedObjectContext(entity, context)
        };
        for (active, name, valid) in [
            (true, ns_string!("A"), true),
            (second_active, ns_string!("Inactive"), false),
        ] {
            let user = insert(ns_string!("User"));
            user.setValue_forKey(Some(&NSNumber::new_bool(active)), ns_string!("IsActive"));
            let unfinished = insert(ns_string!("Macro"));
            unfinished.setValue_forKey(Some(&user), ns_string!("user"));
            for good in [true, false] {
                let item = insert(ns_string!("Macro"));
                item.setValue_forKey(Some(&user), ns_string!("user"));
                let title = if good { name } else { ns_string!("Unknown") };
                item.setValue_forKey(Some(title), ns_string!("MacroName"));
                // Leave the library position unset, even on the valid macro.
                for i in [2, 0, 1] {
                    let row = insert(ns_string!("Event"));
                    row.setValue_forKey(Some(&item), ns_string!("macro"));
                    row.setValue_forKey(Some(&NSNumber::new_i64(i)), ns_string!("Sequence"));
                    let kind = match i {
                        1 if !good || !valid => ns_string!("INVALID"),
                        1 => ns_string!("DELAY"),
                        _ => ns_string!("KEYBOARD"),
                    };
                    row.setValue_forKey(Some(kind), ns_string!("EventID"));
                    row.setValue_forKey(Some(&NSNumber::new_i64(0x70004)), ns_string!("HID"));
                    row.setValue_forKey(Some(&NSNumber::new_bool(i == 2)), ns_string!("State"));
                    row.setValue_forKey(Some(&NSNumber::new_i64(125)), ns_string!("Delay"));
                }
            }
        }
        context
            .save()
            .map_err(|e| anyhow::anyhow!("Cannot save test library ({e:?})"))?;
    }
    Ok(())
}

fn sample(second_active: bool) -> Result<Library> {
    let dir = files::private_dir()?;
    let path = dir.path().join("fixture");
    let url = NSURL::from_file_path(&path).unwrap();
    // SAFETY: only the synthetic fixture in its private directory is writable.
    unsafe {
        let model = fixture_model();
        let coordinator = Coordinator::initWithManagedObjectModel(Coordinator::alloc(), &model);
        let store = coordinator
            .addPersistentStoreWithType_configuration_URL_options_error(
                NSBinaryStoreType,
                None,
                Some(&url),
                None,
            )
            .map_err(|e| anyhow::anyhow!("Cannot create test library ({e:?})"))?;
        in_context(&coordinator, |ctx| populate(ctx, second_active))?;
        coordinator
            .removePersistentStore_error(&store)
            .map_err(|e| anyhow::anyhow!("Cannot detach test library ({e:?})"))?;
    }
    let original = std::fs::read(&path)?;
    let copy = files::write_copy(&dir, "copy", &original)?;
    let copy_url = NSURL::from_file_path(&copy).unwrap();
    let result = open(&copy_url, &fixture_model(), &read_options());
    assert_eq!(std::fs::read(copy)?, original);
    assert_eq!(std::fs::read(path)?, original);
    result
}

#[test]
fn binary_store_only_reads_active_account_and_skips_partial_macros() -> Result<()> {
    let (drafts, warnings) = autoreleasepool(|_| sample(false))?;
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].name, "A");
    assert_eq!(
        drafts[0].steps,
        [Step::Down(4), Step::Delay(125), Step::Up(4)]
    );
    assert_eq!(warnings.len(), 2);
    assert!(warnings.iter().any(|w| w.contains("Unknown")));
    assert!(warnings.iter().any(|w| w.contains("invalid name")));
    Ok(())
}

#[test]
fn refuses_to_merge_accounts_without_an_unambiguous_active_user() {
    let result = autoreleasepool(|_| sample(true));
    assert!(
        result
            .err()
            .is_some_and(|e| e.to_string().contains("one active user"))
    );
}
