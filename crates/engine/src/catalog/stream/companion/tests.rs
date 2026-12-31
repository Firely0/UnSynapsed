//! Hand-authored responses for the two Chelsea providers. Nothing here
//! discovers an installation, opens a serial port or makes a connection.
use super::*;
use serde_json::{Value, json};
use std::collections::VecDeque;

struct Service {
    owner: Endpoint,
    invalid: bool,
    reopened: bool,
    calls: Vec<Value>,
    replies: VecDeque<Result<Value>>,
}
impl Service {
    fn new() -> Self {
        Self {
            owner: Endpoint {
                process: 42,
                port: 49153,
                started: 7,
            },
            invalid: false,
            reopened: false,
            calls: Vec::new(),
            replies: VecDeque::new(),
        }
    }
    fn writes(&self) -> usize {
        self.calls
            .iter()
            .filter(|v| v["name"] == "setCurrentProfile")
            .count()
    }
    fn snapshot(&mut self, pid: u16, current: usize, dynamic: bool) {
        let entries = json!([
            {
                "profileName":"opaque1",
                "applicationName":"editor",
                "applicationDisplayName":"Editor",
                "profileDisplayName":"Audio"
            },
            {
                "profileName":"opaque2",
                "applicationName":"editor",
                "applicationDisplayName":"Editor",
                "profileDisplayName":"Video"
            }
        ]);
        let devices = json!([
            {"deviceType": format!("{pid:04X}"), "serialNumber":"Example-8734"},
            {"deviceType":"FFFF", "serialNumber":"Ignored"}
        ]);
        for data in [
            devices,
            json!({"$values":entries}),
            entries[current].clone(),
            json!({"isEnabled":dynamic}),
        ] {
            self.replies.push_back(Ok(json!({
                "id":5426, "messageType":"Response", "failed":false, "data":data
            })));
        }
    }
    fn get(&mut self, unit: Unit) -> Review {
        self.snapshot(unit.pid, 0, false);
        protocol::run(self, unit, None).unwrap()
    }
    fn reply(&mut self, index: usize) -> &mut Value {
        self.replies[index].as_mut().unwrap()
    }
}
impl protocol::Link for Service {
    fn endpoint(&self) -> Endpoint {
        self.owner
    }
    fn check(&self) -> Result<()> {
        if self.invalid {
            Err(Problem::Service)
        } else {
            Ok(())
        }
    }
    fn exchange(&mut self, request: Value) -> Result<Value> {
        self.calls.push(request);
        self.replies.pop_front().expect("unexpected request")
    }
    fn reconnect(&mut self) -> Result<()> {
        assert!(!self.reopened);
        self.reopened = true;
        Ok(())
    }
}

#[test]
fn both_models_address_one_verified_profile_by_wire_key_and_read_back() {
    for pid in [0x0d06, 0x0d09] {
        let unit = Unit::new(pid, b"desk", 1);
        let mut service = Service::new();
        let review = service.get(unit);
        assert_eq!(review.labels(), &["Editor · Audio", "Editor · Video"]);
        assert_eq!(review.active(), 0);
        assert!(!review.dynamic());
        for (call, name) in service.calls.iter().zip([
            "GetDeviceList",
            "getProfileList",
            "getCurrentProfile",
            "getFollowMode",
        ]) {
            assert_eq!(
                call,
                &json!({
                    "name": name, "id":5426, "parameters":{"deviceType":format!("{pid:04X}")}
                })
            );
        }
        service.snapshot(pid, 0, false);
        service.replies.push_back(Err(Problem::Service)); // Lost acknowledgment.
        service.snapshot(pid, 1, false);
        let after = protocol::run(&mut service, unit, Some((&review, 1))).unwrap();
        assert_eq!(after.active(), 1);
        assert_eq!(service.calls.len(), 13);
        assert_eq!(service.writes(), 1);
        assert_eq!(
            service.calls[8],
            json!({
                "id":5426, "name":"setCurrentProfile",
                "parameters":{"deviceType":format!("{pid:04X}"),"profileName":"opaque2","applicationName":"editor"}
            })
        );
        assert!(service.reopened && service.replies.is_empty());
        assert!(request(unit, None, &AtomicBool::new(false)).is_err());
    }
}

#[test]
fn duplicates_unsafe_labels_wrong_owner_or_dynamic_mode_never_allow_a_write() {
    let pid = 0x0d09;
    let unit = Unit::new(pid, b"desk", 1);
    for fault in 0..20 {
        let mut service = Service::new();
        let mut review = service.get(unit);
        service.snapshot(pid, 0, false);
        let mut index = 1;
        match fault {
            0 => service.invalid = true,
            1 => service.owner.started += 1,
            2 => service.owner.port += 1,
            3 => review.unit = Unit::new(pid, b"desk", 2),
            4 => review.at -= Duration::from_secs(61),
            5 => index = 0,
            6 => index = 2,
            7 => service.reply(0)["data"][0]["serialNumber"] = json!("Other-SN"),
            8 => service.reply(0)["data"][0]["deviceType"] = json!("0D06"),
            9 => service.reply(0)["data"][1]["deviceType"] = json!("0D09"),
            10 => service.reply(3)["data"]["isEnabled"] = json!(true),
            11 => review.profiles.dynamic = true,
            12 => service.reply(2)["data"]["profileName"] = json!("unknown"),
            13 => service.reply(1)["data"]["$values"][1]["profileName"] = json!("opaque1"),
            14 => service.reply(1)["data"]["$values"][1]["profileDisplayName"] = json!("audio"),
            15 => {
                service.reply(1)["data"]["$values"][1]["profileDisplayName"] =
                    json!("safe\u{202e}hidden")
            }
            16 => {
                service.reply(1)["data"]["$values"][1]["profileDisplayName"] = json!("two\nlines")
            }
            17 => service.reply(1)["data"]["$values"][1]["profileName"] = json!("x".repeat(512)),
            18 => service.reply(1)["data"]["$values"][1]["applicationName"] = json!("other"),
            _ => service.reply(3)["data"]["isEnabled"] = json!(0),
        }
        assert!(
            protocol::run(&mut service, unit, Some((&review, index))).is_err(),
            "{fault}"
        );
        assert_eq!(service.writes(), 0);
    }
}

#[test]
fn unsolicited_or_malformed_replies_cannot_authorize_a_switch() {
    let pid = 0x0d06;
    let unit = Unit::new(pid, b"desk", 1);
    for fault in 0..6 {
        let mut service = Service::new();
        service.snapshot(pid, 0, false);
        match fault {
            0 => service.reply(0)["messageType"] = json!("Event"),
            1 => service.reply(1)["id"] = json!(4000),
            2 => service.reply(2)["failed"] = json!(true),
            3 => service.reply(1)["data"] = json!(vec![Value::Null; 257]),
            4 => service.reply(3)["data"] = Value::Null,
            _ => service.reply(0)["data"][0]["serialNumber"] = json!("000000000"),
        }
        assert!(protocol::run(&mut service, unit, None).is_err(), "{fault}");
        assert_eq!(service.writes(), 0);
    }
}

#[test]
fn even_a_positive_ack_is_not_a_readback_or_permission_to_retry() {
    let pid = 0x0d06;
    let unit = Unit::new(pid, b"desk", 1);
    for fault in 0..4 {
        let mut service = Service::new();
        let review = service.get(unit);
        service.snapshot(pid, 0, false);
        service.replies.push_back(Ok(json!({"failed":false})));
        service.snapshot(pid, usize::from(fault != 0), fault == 1);
        if fault == 2 {
            service.reply(5)["data"][0]["serialNumber"] = json!("Other-SN");
        } else if fault == 3 {
            service.replies[5] = Err(Problem::Service);
        }
        let result = protocol::run(&mut service, unit, Some((&review, 1)));
        assert_eq!(result.err(), Some(Problem::Unconfirmed));
        assert!(service.reopened);
        assert_eq!(service.writes(), 1);
    }
}
