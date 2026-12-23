//! Native access is confined to private copies. Core Data handles its binary
//! format, and neither migration nor custom Razer entity classes are needed.
use super::{Event, MAX_EVENTS, Sequence, decode, files};
use anyhow::{Context, Result, bail, ensure};
use block2::StackBlock;
use objc2::{
    AllocAnyThread, DowncastTarget,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_core_data::{
    NSBinaryStoreType, NSFetchRequest, NSInferMappingModelAutomaticallyOption, NSManagedObject,
    NSManagedObjectContext, NSManagedObjectContextConcurrencyType, NSManagedObjectModel,
    NSMigratePersistentStoresAutomaticallyOption, NSPersistentStoreCoordinator,
    NSReadOnlyPersistentStoreOption,
};
use objc2_foundation::{NSDictionary, NSNumber, NSPredicate, NSSet, NSString, NSURL, ns_string};
use std::{cell::RefCell, path::Path};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

type Coordinator = NSPersistentStoreCoordinator;
type Library = (Vec<Sequence>, Vec<String>);

pub(in crate::synapse) fn read(path: &Path, warnings: &mut Vec<String>) -> Result<Vec<Sequence>> {
    let dir = files::private_dir()?;
    let current = files::current_model()?;
    let copy = files::write_copy(&dir, "RzDataStore", &files::store(path)?)?;
    let (drafts, notes) = autoreleasepool(|_| {
        let url = NSURL::from_file_path(&copy).context("Invalid temporary file URL")?;
        let options = read_options();
        // SAFETY: standard Core Data type, read-only options, private regular file.
        let metadata = unsafe {
            Coordinator::metadataForPersistentStoreOfType_URL_options_error(
                NSBinaryStoreType,
                &url,
                Some(&options),
            )
        }
        .map_err(|e| anyhow::anyhow!("Cannot read Synapse 2 store metadata ({})", e.code()))?;
        let mut candidates = vec![current].into_iter();
        let mut older = false;
        let mut version = 0;
        loop {
            let Some(bytes) = candidates.next() else {
                ensure!(
                    !older,
                    "No matching Synapse 2 model. Export the macros as XML instead."
                );
                candidates = files::legacy_models()?.into_iter();
                older = true;
                continue;
            };
            let path = files::write_copy(&dir, &format!("model-{version}.mom"), &bytes)?;
            version += 1;
            let url_model = NSURL::from_file_path(path).context("Invalid model URL")?;
            // SAFETY: only a verified compiled model is passed here. All entities
            // use Apple's built-in class and the model is still unattached.
            let model = unsafe {
                let model = NSManagedObjectModel::initWithContentsOfURL(
                    NSManagedObjectModel::alloc(),
                    &url_model,
                )
                .context("Cannot load the installed Synapse 2 model")?;
                for entity in model.entities().iter() {
                    entity.setManagedObjectClassName(Some(ns_string!("NSManagedObject")));
                }
                if !model.isConfiguration_compatibleWithStoreMetadata(None, &metadata) {
                    continue;
                }
                model
            };
            return open(&url, &model, &options);
        }
    })?;
    warnings.extend(notes);
    Ok(drafts)
}

fn read_options() -> Retained<NSDictionary> {
    let yes = NSNumber::new_bool(true);
    let no = NSNumber::new_bool(false);
    // SAFETY: these are Core Data's constant option keys. Erasing the types of
    // a read-only NSDictionary only widens NSString and NSNumber to id.
    unsafe {
        let keys = [
            NSReadOnlyPersistentStoreOption,
            NSMigratePersistentStoresAutomaticallyOption,
            NSInferMappingModelAutomaticallyOption,
        ];
        let typed = NSDictionary::<NSString, NSNumber>::from_slices(&keys, &[&yes, &no, &no]);
        Retained::cast_unchecked(typed)
    }
}

fn open(url: &NSURL, model: &NSManagedObjectModel, options: &NSDictionary) -> Result<Library> {
    // SAFETY: the matching in-memory model and its local file URL both
    // outlive the coordinator. No context has unsaved changes.
    unsafe {
        let coordinator = Coordinator::initWithManagedObjectModel(Coordinator::alloc(), model);
        let store = coordinator
            .addPersistentStoreWithType_configuration_URL_options_error(
                NSBinaryStoreType,
                None,
                Some(url),
                Some(options),
            )
            .map_err(|e| anyhow::anyhow!("Cannot open Synapse 2 library ({})", e.code()))?;
        ensure!(
            store.isReadOnly(),
            "The Synapse 2 copy did not open read-only"
        );
        let result = in_context(&coordinator, active_library);
        coordinator
            .removePersistentStore_error(&store)
            .map_err(|e| anyhow::anyhow!("Cannot close Synapse 2 copy ({})", e.code()))?;
        result
    }
}

// Core Data objects remain on their private queue. Return only owned Rust data.
fn in_context<T: Send>(
    coordinator: &Coordinator,
    f: impl Fn(&NSManagedObjectContext) -> Result<T> + Sync,
) -> Result<T> {
    // SAFETY: create and bind the context before use, then access it solely
    // within the synchronous queue callback, which completes before return.
    let context = unsafe {
        let context = NSManagedObjectContext::initWithConcurrencyType(
            NSManagedObjectContext::alloc(),
            NSManagedObjectContextConcurrencyType::PrivateQueueConcurrencyType,
        );
        context.setPersistentStoreCoordinator(Some(coordinator));
        context
    };
    let result = RefCell::new(None);
    // SAFETY: performBlockAndWait invokes the borrowed block synchronously.
    // There is no concurrent access to result.
    unsafe {
        context.performBlockAndWait(&StackBlock::new(|| {
            result.replace(Some(autoreleasepool(|_| f(&context))));
        }));
    }
    result
        .into_inner()
        .context("Core Data did not run the import")?
}

fn value<T: DowncastTarget>(row: &NSManagedObject, key: &NSString) -> Result<Retained<T>> {
    // SAFETY: all keys are literals defined by the verified Core Data model.
    unsafe { row.valueForKey(key) }
        .and_then(|v| v.downcast().ok())
        .context("Missing or invalid Synapse 2 field")
}

fn number(row: &NSManagedObject, key: &NSString) -> Result<i64> {
    Ok(value::<NSNumber>(row, key)?.as_i64())
}

fn owned(row: &NSManagedObject, key: &NSString, parent: &NSManagedObject) -> Result<()> {
    let owner = value::<NSManagedObject>(row, key)?;
    ensure!(std::ptr::eq(&*owner, parent), "Mismatched Synapse 2 owner");
    Ok(())
}

fn active_library(context: &NSManagedObjectContext) -> Result<Library> {
    // SAFETY: the verified schema has User.IsActive. The fetch and all object
    // access run on the context's private queue and return managed objects.
    let users = unsafe {
        let request =
            NSFetchRequest::<NSManagedObject>::fetchRequestWithEntityName(ns_string!("User"));
        let predicate =
            NSPredicate::predicateWithFormat_argumentArray(ns_string!("IsActive == YES"), None);
        request.setPredicate(Some(&predicate));
        request.setFetchLimit(2);
        // The generated execute method takes an untyped NSFetchRequest.
        let request: Retained<NSFetchRequest> = Retained::cast_unchecked(request);
        context
            .executeFetchRequest_error(&request)
            .map_err(|e| anyhow::anyhow!("Cannot find the active Synapse 2 user ({})", e.code()))?
    };
    ensure!(
        users.count() == 1,
        "Select exactly one active user in Synapse 2 first"
    );
    let user = object(users.objectAtIndex(0))?;
    let macros = value::<NSSet>(&user, ns_string!("macro"))?;
    ensure!(
        macros.count() <= crate::synapse::sources::MAX_FILES,
        "Too many Synapse 2 macros"
    );
    let mut imported = Vec::new();
    let mut warnings = Vec::new();
    let mut budget = 1_000_000usize;
    for entry in macros.iter() {
        let entry = object(entry)?;
        owned(&entry, ns_string!("user"), &user)?;
        let events = value::<NSSet>(&entry, ns_string!("event"))?;
        budget = budget
            .checked_sub(events.count())
            .context("Synapse 2 library is too large")?;
        let Some(name) = value::<NSString>(&entry, ns_string!("MacroName"))
            .ok()
            .filter(|s| (1..=1024).contains(&s.len()))
        else {
            warnings.push("Skipped a Synapse 2 macro with a missing or invalid name.".into());
            continue;
        };
        let name = name.to_string();
        match sequence(&entry, &name, &events) {
            // The macro's library position is optional. Its events still
            // require distinct, explicit positions for accurate playback.
            Ok(seq) => imported.push((
                number(&entry, ns_string!("Sequence")).unwrap_or(i64::MAX),
                seq,
            )),
            Err(e) => warnings.push(format!("Skipped Synapse 2 macro “{name}”. {e}")),
        }
    }
    imported.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.name.cmp(&y.name)));
    Ok((imported.into_iter().map(|(_, seq)| seq).collect(), warnings))
}

fn object(value: Retained<AnyObject>) -> Result<Retained<NSManagedObject>> {
    value.downcast().ok().context("Invalid Synapse 2 object")
}

fn sequence(entry: &NSManagedObject, name: &str, events: &NSSet) -> Result<Sequence> {
    ensure!(events.count() <= MAX_EVENTS, "Oversized macro");
    let mut rows = Vec::with_capacity(events.count());
    for row in events.iter() {
        let row = object(row)?;
        owned(&row, ns_string!("macro"), entry)?;
        let kind = value::<NSString>(&row, ns_string!("EventID"))?;
        ensure!(kind.len() <= 32, "Invalid event type");
        let input = match kind.to_string().as_str() {
            "KEYBOARD" => Event::Keyboard {
                hid: number(&row, ns_string!("HID"))?,
                released: released(&row)?,
            },
            "MOUSE" => Event::Mouse {
                button: number(&row, ns_string!("Button"))?,
                released: released(&row)?,
            },
            "DELAY" => Event::Delay(number(&row, ns_string!("Delay"))?),
            _ => bail!("Unsupported Synapse 2 event"),
        };
        rows.push((number(&row, ns_string!("Sequence"))?, input));
    }
    decode(name, rows)
}

fn released(row: &NSManagedObject) -> Result<bool> {
    match number(row, ns_string!("State"))? {
        0 => Ok(false),
        1 => Ok(true),
        _ => bail!("Invalid Synapse 2 button state"),
    }
}
