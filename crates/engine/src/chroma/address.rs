//! Map public SDK device identifiers to catalog models, independently of hardware I/O.
use super::{
    Frame, Kind,
    frame::{Response, legacy},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

// Razer's REST v4 device-specific endpoint uses the identifiers in the
// v3.4 header. Only the virtual Desktop remains in the current C++ header.
// https://assets.razerzone.com/dev_portal/REST/html/_rz_chroma_s_d_k_defines_8h_source.html
// https://assets.razerzone.com/dev_portal/REST/html/md__r_e_s_t_external_09_device_specific.html
const DESKTOP: &str = "EB96AB11-E327-4BC0-B3E3-862BBB963B5D";
// Razer names the HDK's model GUID CHROMABOX in its Chroma Link group.
// https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/CChromaEditorLibrary/RzChromaSDKDefines.h#L149-L151
const HDK: u16 = 0x0f09;

// These are *model* IDs in devices/catalog.tsv. Connections with the same
// model are resolved by Snapshot::product. Some legacy wireless connections
// and Blade revisions have separate model rows (docs/legacy-usb.md).
// Do not include a successor on the strength of a shared product name.
const DEVICES: &[(&str, Kind, &[u16])] = &{
    use Kind::*;
    [
        ("2EA1BB63-CA28-428D-9F06-196B88330BBB", Keyboard, &[0x0203]), // BlackWidow Chroma
        ("ED1C1B82-BFBE-418F-B49D-D03F05B149DF", Keyboard, &[0x0209]), // BlackWidow TE Chroma
        ("18C5AD9B-4326-4828-92C4-2669A66D2283", Keyboard, &[0x0204]), // DeathStalker Chroma
        ("872AB2A9-7959-4478-9FED-15F6186E72E4", Keyboard, &[0x0211]), // Overwatch keyboard
        ("5AF60076-ADE9-43D4-B574-52599293B554", Keyboard, &[0x0216]), // BlackWidow X Chroma
        ("2D84DD51-3290-4AAC-9A89-D8AFDE38B57C", Keyboard, &[0x021a]), // BlackWidow X TE
        ("803378C1-CC48-4970-8539-D828CC1D420A", Keyboard, &[0x021e]), // Ornata Chroma
        (
            "C83BDFE8-E7FC-40E0-99DB-872E23F19891",
            Keyboard,
            &[0x0205, 0x0220, 0x022d, 0x0232],
        ), // Blade Stealth
        (
            "F2BEDFAF-A0FE-4651-9D41-B6CE603A3DDD",
            Keyboard,
            &[0x020f, 0x0224],
        ), // Blade
        (
            "A73AC338-F0E5-4BF7-91AE-DD1F7E1737A5",
            Keyboard,
            &[0x0210, 0x0225, 0x022f],
        ), // Blade Pro
        ("F85E7473-8F03-45B6-A16E-CE26CB8D2441", Keyboard, &[0x0227]), // Huntsman
        ("16BB5ABD-C1CD-4CB3-BDF7-62438748BD98", Keyboard, &[0x0228]), // BlackWidow Elite
        ("AEC50D91-B1F1-452F-8E16-7B73F376FDF3", Mouse, &[0x0043]),    // DeathAdder Chroma
        ("7EC00450-E0EE-4289-89D5-0D879C19061A", Mouse, &[0x0046]),    // Mamba TE
        ("FF8A5929-4512-4257-8D59-C647BF9935D0", Mouse, &[0x004c]),    // Diamondback Chroma
        (
            "D527CBDC-EB0A-483A-9E89-66D50463EC6C",
            Mouse,
            &[0x0044, 0x0045],
        ), // Mamba RGB
        (
            "D714C50B-7158-4368-B99C-601ACB985E98",
            Mouse,
            &[0x003e, 0x003f],
        ), // Naga Epic Chroma
        ("F1876328-6CA4-46AE-BE04-BE812B414433", Mouse, &[0x0053]),    // Naga Chroma
        ("52C15681-4ECE-4DD9-8A52-A1418459EB34", Mouse, &[0x0048]),    // Orochi RGB incl. BLE 0056
        ("195D70F5-F285-4CFF-99F2-B8C0E9658DB4", Mouse, &[0x0050]),    // Naga Hex V2
        ("77834867-3237-4A9F-AD77-4A46C4183003", Mouse, &[0x005c]),    // DeathAdder Elite
        ("CD1E09A5-D5E6-4A6C-A93B-E6D9BF1D2092", Headset, &[0x0504]),  // Kraken 7.1 Chroma
        ("DF3164D7-5408-4A0E-8A7F-A7412F26BEBF", Headset, &[0x0a02]),  // ManO'War
        ("7FB8A36E-9E74-4BB3-8C86-CAC7F7891EBD", Headset, &[0x0510]),  // Kraken 7.1 V2
        // The Kitty's separate Chroma controller, never its audio function (0521).
        ("FB357780-4617-43A7-960F-D1190ED54806", Link, &[0x0f19]),
        ("80F95A94-73D2-48CA-AE9A-0986789A9AF2", Mousepad, &[0x0c00]), // Firefly
        ("00F0545C-E180-4AD1-8E8A-419061CE505E", Keypad, &[0x0208]),   // Tartarus Chroma
        ("9D24B0AB-0162-466C-9640-7A924AA4D9FD", Keypad, &[0x0207]),   // Orbweaver Chroma
        ("35F6F18D-1AE5-436C-A575-AB44A127903A", Link, &[0x0f00]),     // Lenovo Y900
        ("47DB1FA7-6B9B-4EE6-B6F4-4071A3B2053B", Link, &[0x0f01]),     // Lenovo Y27
        ("0201203B-62F3-4C50-83DD-598BABD208E0", Link, &[0x0215]),     // Core
        ("BB2E9C9B-B0D2-461A-BA52-230B5D6C3609", Link, &[HDK]),
        ("45B308F2-CD44-4594-8375-4D5945AD880E", Headset, &[0x0517]), // Nommo Chroma
        ("3017280B-D7F9-4D7B-930E-7B47181B46B5", Headset, &[0x0518]), // Nommo Pro
    ]
};

/// The public REST model address, where one exists. This describes the
/// client's vocabulary. It cannot grant access to any particular device.
pub fn model_guid(model: u16) -> Option<&'static str> {
    DEVICES
        .iter()
        .find(|(_, _, models)| models.contains(&model))
        .map(|&(id, _, _)| id)
}

/// Only lightable devices from the desktop's current inventory. No path,
/// address, serial, process or unit identity reaches the local service.
#[derive(Default)]
pub struct Inventory {
    pub(super) classes: u8,
    virtuals: u8,
    dedicated: BTreeMap<Kind, u32>,
    models: BTreeMap<u16, (Kind, u32)>,
}

impl Inventory {
    /// Multiple editors can share the same virtual stream.
    pub fn include(&mut self, class: Kind) {
        self.classes |= class.bit();
        self.virtuals |= class.bit();
    }

    /// One verified physical endpoint, deduplicated locally by the caller.
    /// The public address is still a canvas shared by all such endpoints.
    pub fn add_endpoint(&mut self, class: Kind) {
        self.classes |= class.bit();
        *self.dedicated.entry(class).or_default() += 1;
    }

    /// The caller filters by physical arrival and owner. Also require the
    /// exact catalog game route here, even when a model has a known GUID.
    /// Dedicated players and virtual streams use separate canvas counts.
    pub fn add(&mut self, product: &crate::catalog::Product) {
        if !crate::catalog::scenes::classic::candidate(product.pid)
            && crate::catalog::scenes::game_candidate(product.pid)
            && let Some(catalog) = crate::catalog::PRODUCTS.get(&product.pid)
            && catalog.model == product.model
        {
            self.add_model(catalog);
        }
    }

    // Address and selector tests can populate a hypothetical inventory
    // without changing what can ever appear in the desktop inventory.
    pub fn add_classic(&mut self, ready: crate::catalog::scenes::classic::Ready) {
        if let Some(product) = crate::catalog::PRODUCTS.get(&ready.unit().pid) {
            self.add_model(product);
        }
    }

    pub(super) fn add_model(&mut self, product: &crate::catalog::Product) {
        let kind = Kind::for_product(product);
        self.classes |= kind.bit();
        self.models.entry(product.model).or_insert((kind, 0)).1 += 1;
    }

    pub(super) fn count(&self, models: &[u16]) -> u32 {
        models
            .iter()
            .filter_map(|model| self.models.get(model).map(|(_, count)| count))
            .sum()
    }

    // IsConnected uses DEVICE_INFO_TYPE, not the six registration bits.
    // Filter by canvas *before* counting types. Some Blades and speakers
    // use Chroma Link, while others use the keyboard or headset canvas.
    pub(super) fn counts_by_type(&self, visible: u8) -> [u32; 8] {
        let mut counts = [0; 8];
        for (&model, &(kind, count)) in &self.models {
            if visible & kind.bit() != 0 {
                counts[device_type(kind, model) as usize - 1] += count;
            }
        }
        for kind in Kind::ALL {
            if visible & kind.bit() != 0 {
                counts[canvas_type(kind) as usize - 1] +=
                    self.dedicated.get(&kind).copied().unwrap_or_default()
                        + u32::from(self.virtuals & kind.bit() != 0);
            }
        }
        counts
    }

    // A model-specific claim never hides generic Link streams or a
    // different model. Only connected, allowed devices confer access.
    pub(super) fn has_unclaimed(&self, classes: u8, claimed: &BTreeSet<u16>) -> bool {
        let classes = classes & self.classes;
        classes != 0
            && (claimed.is_empty()
                || classes & self.virtuals != 0
                || self.dedicated.keys().any(|kind| classes & kind.bit() != 0)
                || self.models.iter().any(|(model, (kind, _))| {
                    classes & kind.bit() != 0 && !claimed.contains(model)
                }))
    }

    #[cfg(test)]
    pub(super) fn classes(classes: u8) -> Self {
        Self {
            classes,
            virtuals: classes,
            ..Default::default()
        }
    }
}

// DEVICE_INFO_TYPE::DeviceType differs from the six canvas classes and
// from the APPINFOTYPE support mask. Both queries use the same type IDs.
// https://github.com/WyvrnOfficial/CSDK_ChromaSDK_GameSample/blob/b8b93e912793a7ae39c0376c401cf3936689fff4/Razer/RzChromaSDKTypes.h#L57-L69
pub(super) fn device_type(kind: Kind, model: u16) -> u32 {
    match crate::catalog::PRODUCTS[&model].family {
        "Laptop" => 6,
        "Speaker" => 7,
        _ => canvas_type(kind),
    }
}

fn canvas_type(kind: Kind) -> u32 {
    match kind {
        Kind::Keyboard => 1,
        Kind::Mouse => 2,
        Kind::Headset => 3,
        Kind::Mousepad => 4,
        Kind::Keypad => 5,
        Kind::Link => 8,
    }
}

// Addresses sort broadest first. A new class-wide command supersedes
// earlier per-model colors. A later model command narrows just that model.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Address(pub(super) Kind, pub(super) Option<u16>);
impl Address {
    pub(super) fn publish<T>(self, frames: &mut BTreeMap<Self, T>, value: T) {
        if self.1.is_none() {
            frames.retain(|address, _| address.0 != self.0);
        }
        frames.insert(self, value);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Endpoint<'a> {
    Class(Kind),
    Unity(Kind, &'a str),
    Device(Kind, &'static [u16]),
    Desktop,
}

impl<'a> Endpoint<'a> {
    pub(super) fn parse(path: &'a str, kinds: &BTreeSet<Kind>) -> Option<Self> {
        let endpoint = if let Some(id) = path.strip_prefix("devid=") {
            if id.eq_ignore_ascii_case(DESKTOP) {
                return Some(Self::Desktop);
            }
            let &(_, kind, models) = DEVICES.iter().find(|d| id.eq_ignore_ascii_case(d.0))?;
            Self::Device(kind, models)
        } else if let Some((name, operation)) = path.split_once('/') {
            Self::Unity(Kind::parse(name)?, operation)
        } else {
            Self::Class(Kind::parse(path)?)
        };
        match endpoint {
            Self::Class(kind) | Self::Unity(kind, _) | Self::Device(kind, _)
                if kinds.contains(&kind) =>
            {
                Some(endpoint)
            }
            _ => None,
        }
    }

    pub(super) fn decode(self, kinds: &BTreeSet<Kind>, v: &Value) -> Option<Effect> {
        if v.get("effects").is_some() {
            return None;
        }
        let frames: Box<[_]> = match self {
            Self::Device(kind, models) if !models.is_empty() => {
                if let [model] = models
                    && let Some(response) = Response::parse(kind, v)
                    && !response.partial()
                {
                    return Some(Effect::Reactive(Address(kind, Some(*model)), response));
                }
                let frame = Arc::new(match (kind, models) {
                    (Kind::Link, [HDK]) => Frame::hdk(v)?,
                    _ => Frame::device(kind, v)?,
                });
                models
                    .iter()
                    .map(|&model| (Address(kind, Some(model)), frame.clone()))
                    .collect()
            }
            Self::Device(..) => return None,
            Self::Desktop => Frame::desktop(kinds, v)?
                .into_iter()
                .map(|frame| (Address(frame.kind, None), Arc::new(frame)))
                .collect(),
            Self::Class(kind) => {
                if let Some(response) = Response::parse(kind, v) {
                    return Some(Effect::Reactive(Address(kind, None), response));
                }
                if let Some(program) = legacy::Program::parse(kind, v) {
                    return Some(Effect::Legacy(Address(kind, None), program));
                }
                Box::new([(Address(kind, None), Arc::new(Frame::parse(kind, v)?))])
            }
            Self::Unity(kind, op) => {
                Box::new([(Address(kind, None), Arc::new(Frame::unity(kind, op, v)?))])
            }
        };
        Some(Effect::Frames(frames))
    }
}

// One stored ID replays the same set of addresses in one feed lock.
pub(super) enum Effect {
    Frames(Box<[(Address, Arc<Frame>)]>),
    Legacy(Address, legacy::Program),
    Reactive(Address, Response),
}

impl Effect {
    pub(super) fn addresses(&self) -> impl Iterator<Item = Address> + '_ {
        let (frames, extra) = match self {
            Self::Frames(items) => (&**items, None),
            Self::Legacy(target, _) | Self::Reactive(target, _) => (&[][..], Some(*target)),
        };
        frames.iter().map(|(address, _)| *address).chain(extra)
    }

    pub(super) fn partial(&self) -> bool {
        matches!(self, Self::Legacy(_, program) if program.partial())
            || matches!(self, Self::Reactive(_, response) if response.partial())
    }

    pub(super) fn publish(&self, frames: &mut BTreeMap<Address, legacy::Canvas>) -> bool {
        match self {
            Self::Frames(items) => {
                for (address, frame) in items {
                    address.publish(frames, legacy::Canvas::fixed(frame.clone()));
                }
            }
            Self::Legacy(target, program) => {
                return program.apply(*target, frames, std::time::Instant::now());
            }
            Self::Reactive(..) => return false, // Requires a live per-registration grant.
        }
        true
    }

    pub(super) fn bytes(&self) -> usize {
        // Charge once per address, conservatively including shared planes.
        size_of::<Self>()
            + match self {
                Self::Frames(items) => {
                    size_of_val(&**items)
                        + items.iter().map(|(_, frame)| frame.bytes()).sum::<usize>()
                }
                Self::Legacy(..) | Self::Reactive(..) => 0,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::PRODUCTS,
        chroma::{
            Feed,
            api::Session,
            testing::{color, registration, send, with_server},
        },
    };
    use serde_json::json;

    #[test]
    fn every_catalog_connection_counts_once_on_its_registered_canvas() {
        for (&pid, product) in PRODUCTS.iter() {
            let kind = Kind::for_product(product);
            let selector = match product.family {
                "Laptop" if matches!(kind, Kind::Keyboard | Kind::Link) => 6,
                "Speaker" if matches!(kind, Kind::Headset | Kind::Link) => 7,
                _ => canvas_type(kind),
            };
            let mut inventory = Inventory::default();
            inventory.add_model(product);
            let mut expected = [0; 8];
            expected[selector as usize - 1] = 1;
            assert_eq!(inventory.counts_by_type(kind.bit()), expected, "{pid:04X}");
            assert_eq!(inventory.counts_by_type(!kind.bit()), [0; 8], "{pid:04X}");
        }
    }

    #[test]
    fn every_published_guid_reaches_only_its_catalog_models_and_their_connections() {
        let mut ids = BTreeSet::new();
        let mut models = BTreeSet::new();
        assert_eq!(DEVICES.len(), 34);
        for &(guid, kind, targets) in DEVICES {
            assert!(ids.insert(guid) && guid != DESKTOP);
            assert!(!targets.is_empty(), "{guid} has no catalog model");
            assert_eq!(
                guid.split('-').map(str::len).collect::<Vec<_>>(),
                [8, 4, 4, 4, 12]
            );
            assert!(guid.bytes().all(|c| c == b'-' || c.is_ascii_hexdigit()));
            for &model in targets {
                assert!(models.insert(model));
                assert_eq!(model_guid(model), Some(guid));
                assert_eq!(PRODUCTS[&model].model, model);
                assert_eq!(Kind::for_product(&PRODUCTS[&model]), kind);
            }

            let feed = Feed::default();
            let mut client = Session::open(&feed, &registration("Model", "game")).unwrap();
            let path = format!("/chromasdk/devid={}", guid.to_ascii_lowercase());
            let saved = client.command("POST", &path, &color(0x112233));
            assert!(!feed.snapshot().active());
            assert_eq!(saved["result"], 0);
            assert_eq!(
                client.command("PUT", "/chromasdk/effect", &saved)["result"],
                0
            );
            let snapshot = feed.snapshot();
            assert!(snapshot.get(kind).is_none());
            for (&pid, product) in PRODUCTS.iter() {
                let paint = snapshot.product(product);
                assert_eq!(
                    paint.is_some(),
                    targets.contains(&product.model),
                    "{guid}, {pid:04X}"
                );
                if let Some(paint) = paint {
                    assert_eq!(paint.frame.zone(0, 0, 1), [0x33, 0x22, 0x11]);
                }
            }
        }
        for id in [
            0x0203, 0x0209, 0x0044, 0x0045, 0x0048, 0x0f19, 0x0f00, 0x0f01, 0x0f09,
        ] {
            assert!(models.contains(&id));
        }
        for id in [
            0x0221, 0x0226, 0x0041, 0x0073, 0x0521, 0x0c04, 0x0f1a, 0x0b00,
        ] {
            assert!(!models.contains(&id));
            assert_eq!(model_guid(id), None);
        }
    }

    #[test]
    fn opted_in_publications_report_registered_routes_independent_of_inventory() {
        let feed = Feed::default();
        let mut info = registration("Mix", "game");
        let mut plain = Session::open(&feed, &info).unwrap();
        let desktop = format!("/chromasdk/devid={DESKTOP}");
        assert_eq!(
            plain.command("PUT", &desktop, &color(9)),
            json!({"result":0})
        );

        info["unsynapsed_routing"] = json!(1);
        let mut session = Session::open(&feed, &info).unwrap();
        let effect = "/chromasdk/effect";
        for (id, kind, _) in DEVICES {
            let path = format!("/chromasdk/devid={id}");
            let mask = json!({"result":0, "published_mask":kind.bit()});
            assert_eq!(session.command("PUT", &path, &color(9)), mask);
            let saved = session.command("POST", &path, &color(7));
            assert!(saved.get("published_mask").is_none());
            assert_eq!(session.command("PUT", effect, &saved), mask);
            assert_eq!(
                session.command("DELETE", effect, &saved),
                json!({"result":0})
            );
            assert_eq!(
                session.command("PUT", effect, &saved),
                json!({"result":1168})
            );
        }
        info["device_supported"] = json!(["keyboard", "chromalink"]);
        let mut pair = Session::open(&feed, &info).unwrap();
        let expected = json!({"result":0,"published_mask":33});
        let id = pair.command("POST", &desktop, &color(0));
        assert_eq!(pair.command("PUT", effect, &id), expected);
        assert_eq!(pair.command("PUT", &desktop, &color(1)), expected);
        assert_eq!(
            pair.command("PUT", "/chromasdk/mouse", &color(2)),
            json!({"result":87})
        );
        let keys = pair.command("POST", "/chromasdk/keyboard", &color(3));
        assert_eq!(
            pair.command("PUT", effect, &json!({"ids":[id["id"],keys["id"]]})),
            json!({"results":[expected,{"result":0,"published_mask":1}]})
        );
    }

    #[test]
    fn chromabox_preserves_four_independent_strips_only_on_the_hdk() {
        with_server(|feed, port| {
            assert!(crate::catalog::scenes::game_candidate(0x0f09));
            let mut info = registration("Strips", "game");
            info["device_supported"] = json!(["chromalink"]);
            let reply = send(port, "POST", "/razer/chromasdk", &info);
            let session = reply["sessionid"].as_u64().unwrap() as u16;
            let path = "/chromasdk/devid=BB2E9C9B-B0D2-461A-BA52-230B5D6C3609";
            let mut colors = [[0xff_ffffu32; 30]; 30];
            for (r, row) in colors.iter_mut().take(4).enumerate() {
                for (c, color) in row.iter_mut().take(16).enumerate() {
                    *color = 0x880000 | (r as u32) << 8 | c as u32;
                }
            }
            let mut body = json!({"effect":"CHROMA_CUSTOM","param":colors});
            let id = send(session, "POST", path, &body);
            assert_eq!(id["result"], 0);
            assert!(!feed.snapshot().active());
            let apply = send(session, "PUT", "/chromasdk/effect", &id);
            assert_eq!(apply["result"], 0);
            let snapshot = feed.snapshot();
            assert!(snapshot.get(Kind::Link).is_none());
            assert!(snapshot.product(&PRODUCTS[&0x0215]).is_none());
            let frame = &snapshot.product(&PRODUCTS[&0x0f09]).unwrap().frame;
            let map = crate::studio::layout::find(0x0f09, 0).unwrap();
            assert_eq!((map.rows, map.cols, map.cells.len()), (4, 16, 64));
            // In Studio the top row shows reversed strip 3 then strip 2.
            // The bottom row shows reversed strip 4 then strip 1.
            for (i, cell) in map.cells.iter().enumerate() {
                let [y, x] = cell.id.to_be_bytes();
                let (r, c) = if x < 16 {
                    (2 + y, 15 - x)
                } else {
                    (1 - y, x - 16)
                };
                assert_eq!(frame.cell(map, cell, i), [c, r, 0x88], "cell {i}");
            }
            for i in 0..4 {
                assert_eq!(frame.zone(0, i, 4), [7, i as u8, 0x88]);
            }
            assert_eq!(frame.zone(0, 0, 1), [7, 1, 0x88]);

            // Invalid padding or a short payload must not replace a frame.
            let class = "/chromasdk/chromalink";
            assert_eq!(send(session, "PUT", class, &body)["result"], 87);
            body["param"][29][29] = json!(0x1000000);
            assert_eq!(send(session, "PUT", path, &body)["result"], 87);
            body["param"] = json!(vec![vec![0; 16]; 4]);
            assert_eq!(send(session, "PUT", path, &body)["result"], 87);
            let after = feed.snapshot();
            assert!(Arc::ptr_eq(
                frame,
                &after.product(&PRODUCTS[&0x0f09]).unwrap().frame
            ));

            // A subsequent class effect reaches the HDK via ordinary Link.
            body["param"] = json!([7, 8, 9, 10, 11]);
            assert_eq!(send(session, "PUT", class, &body)["result"], 0);
            let all = feed.snapshot();
            let link = &all.product(&PRODUCTS[&0x0f09]).unwrap().frame;
            assert_eq!(link.zone(0, 0, 1), [7, 0, 0]);
            assert_eq!(link.cell(map, &map.cells[0], 0), [8, 0, 0]);
            assert_eq!(
                send(session, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
        });
    }

    #[test]
    fn missing_bad_and_unregistered_targets_never_become_a_broadcast() {
        let feed = Feed::default();
        let mut info = registration("Restricted", "application");
        info["device_supported"] = json!(["chromalink"]);
        let mut client = Session::open(&feed, &info).unwrap();
        for path in [
            "BB2E9C9B-B0D2-461A-BA52-230B5D6C3608",
            "2ea1bb63-ca28-428d-9f06-196b88330bbb",
            "00000000-0000-0000-0000-000000000000",
            "{0201203B-62F3-4C50-83DD-598BABD208E0}",
            "0201203B-62F3-4C50-83DD-598BABD208E0/static",
            "0215",
        ] {
            let response = client.command("PUT", &format!("/chromasdk/devid={path}"), &color(255));
            assert_eq!(response, json!({"result":87}), "{path}");
            assert!(!feed.snapshot().active());
        }
    }

    #[test]
    fn desktop_group_replays_registered_classes_together_and_preserves_later_overrides() {
        let feed = Feed::default();
        let mut info = registration("Desktop", "game");
        info["device_supported"] = json!(["keyboard", "mouse"]);
        let mut client = Session::open(&feed, &info).unwrap();
        let path = format!("/chromasdk/devid={DESKTOP}");
        let keyboard = "/chromasdk/devid=2ea1bb63-ca28-428d-9f06-196b88330bbb";
        let none = json!({"effect":"CHROMA_NONE"});
        let grid = json!({"effect":"CHROMA_CUSTOM", "param":vec![vec![0x112233; 37]; 19]});
        let group = client.command("POST", &path, &json!({"effects":[grid, none]}));
        assert_eq!(group["results"].as_array().unwrap().len(), 2);
        assert!(!feed.snapshot().active());
        let sent = |pid| {
            feed.snapshot()
                .product(&PRODUCTS[&pid])
                .map(|p| p.frame.zone(4, 0, 1))
        };
        assert_eq!(client.command("PUT", keyboard, &color(7))["result"], 0);
        assert_eq!(sent(0x0203), Some([7, 0, 0]));
        assert_eq!(sent(0x0227), None);
        assert_eq!(
            client.command("PUT", "/chromasdk/effect", &group["results"][0])["result"],
            0
        );
        for pid in [0x0203, 0x0227, 0x0043] {
            assert_eq!(sent(pid), Some([0x33, 0x22, 0x11]));
        }
        for pid in [0x0208, 0x0c00, 0x0517, 0x0f09] {
            assert_eq!(sent(pid), None);
        }
        client.command("PUT", keyboard, &color(8));
        assert_eq!(sent(0x0203), Some([8, 0, 0]));
        assert_eq!(sent(0x0227), Some([0x33, 0x22, 0x11]));
        let bad = json!({"effect":"CHROMA_CUSTOM","param":vec![vec![0; 37]; 18]});
        assert_eq!(client.command("PUT", &path, &bad)["result"], 87);
        assert_eq!(
            client.command("POST", &path, &json!({"effects":[none,bad]}))["result"],
            87
        );
        assert_eq!(sent(0x0203), Some([8, 0, 0]));
        client.command("PUT", "/chromasdk/effect", &group["results"][1]);
        assert_eq!(sent(0x0203), Some([0; 3]));
        assert_eq!(sent(0x0043), Some([0; 3]));
        assert_eq!(client.command("PUT", &path, &color(9))["result"], 0);
        assert_eq!(sent(0x0227), Some([9, 0, 0]));
        assert_eq!(sent(0x0517), None);
    }

    #[test]
    fn desktop_storage_budget_rejects_whole_groups_and_is_reclaimed_on_delete() {
        let feed = Feed::default();
        let mut client = Session::open(&feed, &registration("Storage", "game")).unwrap();
        let path = format!("/chromasdk/devid={DESKTOP}");
        let grid = json!({"effect":"CHROMA_CUSTOM","param":vec![vec![0; 37]; 19]});
        let group = json!({"effects":vec![grid; 128]});
        let first = client.command("POST", &path, &group);
        let ids: Vec<_> = first["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| &v["id"])
            .collect();
        let mut full = false;
        for _ in 1..32 {
            let result = client.command("POST", &path, &group);
            if result["result"] == 8 {
                assert!(result.get("results").is_none());
                full = true;
                break;
            }
            assert_eq!(result["results"].as_array().unwrap().len(), ids.len());
        }
        assert!(full && !feed.snapshot().active());
        assert_eq!(client.command("PUT", &path, &color(7))["result"], 0);
        let removed = client.command("DELETE", "/chromasdk/effect", &json!({"ids":ids}));
        assert_eq!(removed["results"].as_array().unwrap().len(), ids.len());
        let again = client.command("POST", &path, &group);
        assert_eq!(again["results"].as_array().unwrap().len(), ids.len());
    }
}
