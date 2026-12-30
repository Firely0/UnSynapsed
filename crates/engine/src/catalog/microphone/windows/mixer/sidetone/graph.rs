//! Prove that a candidate pair is on the microphone-to-headset branch,
//! with a separate mic path to the host and a separate playback path.
//! Neither an ID nor a friendly endpoint name grants access on its own.
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Input,
    Output,
    Mute,
    Volume,
    Sum,
    Other,
}

#[derive(Clone)]
pub(super) struct Part {
    pub kind: Kind,
    pub outgoing: Vec<u32>,
}

pub(super) type Graph = BTreeMap<u32, Part>;

fn reach(graph: &Graph, source: u32, skip: Option<u32>) -> BTreeSet<u32> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![source];
    while let Some(id) = pending.pop() {
        if Some(id) != skip && seen.insert(id) {
            pending.extend(graph[&id].outgoing.iter().copied());
        }
    }
    seen
}

pub(super) fn isolated(
    graph: &Graph,
    path: &[u32],
    (mic, phones): (u32, u32),
    (mute, volume): (u32, u32),
) -> bool {
    use Kind::*;
    if graph.len() > 64
        || path.len() > graph.len()
        || path.first() != Some(&mic)
        || path.last() != Some(&phones)
        || path.iter().collect::<BTreeSet<_>>().len() != path.len()
        || [
            (mic, Input),
            (phones, Output),
            (mute, Mute),
            (volume, Volume),
        ]
        .into_iter()
        .any(|(id, kind)| graph.get(&id).is_none_or(|part| part.kind != kind))
    {
        return false;
    }
    let mut incoming: BTreeMap<u32, usize> = graph.keys().map(|&id| (id, 0)).collect();
    for part in graph.values() {
        if (part.kind == Output) != part.outgoing.is_empty()
            || part.outgoing.iter().collect::<BTreeSet<_>>().len() != part.outgoing.len()
        {
            return false;
        }
        for next in &part.outgoing {
            let Some(count) = incoming.get_mut(next) else {
                return false;
            };
            *count += 1;
        }
    }
    // Remove all sources in order. A cycle or a dangling subunit
    // makes provenance ambiguous even if one path looks correct.
    let mut remaining = incoming.clone();
    let mut pending = Vec::new();
    for (&id, part) in graph {
        if (part.kind == Input) != (incoming[&id] == 0) {
            return false;
        }
        if part.kind == Input {
            pending.push(id);
        }
    }
    while let Some(id) = pending.pop() {
        for next in &graph[&id].outgoing {
            let Some(count) = remaining.get_mut(next) else {
                return false;
            };
            *count -= 1;
            if *count == 0 {
                pending.push(*next);
            }
        }
    }
    if remaining.values().any(|&count| count != 0) {
        return false;
    }
    if !path.windows(2).all(|edge| {
        graph
            .get(&edge[0])
            .is_some_and(|p| p.outgoing.contains(&edge[1]))
    }) || !path
        .windows(2)
        .any(|e| e == [mute, volume] || e == [volume, mute])
        || ![mute, volume]
            .into_iter()
            .all(|id| incoming[&id] == 1 && graph[&id].outgoing.len() == 1)
    {
        return false;
    }

    // Everything before the controls must be fed exclusively by the mic.
    // Everything downstream must terminate at the selected headset alone.
    let mut split = false;
    let mut summed = false;
    let mut pair = false;
    for &id in path {
        let p = &graph[&id];
        if id == mute || id == volume {
            pair = true;
        } else if !pair {
            if incoming[&id] > 1 {
                return false;
            }
            split |= p.outgoing.len() > 1;
        } else {
            if p.outgoing.len() > 1 || (incoming[&id] > 1 && p.kind != Sum) {
                return false;
            }
            summed |= p.kind == Sum && incoming[&id] > 1;
        }
    }
    if !split || !summed {
        return false;
    }
    for control in [mute, volume] {
        // No parallel sidetone around the candidate. The host capture
        // sink must remain independently reachable, even if muted.
        let without = reach(graph, mic, Some(control));
        if without.contains(&phones) || !without.iter().any(|i| graph[i].kind == Output) {
            return false;
        }
        if reach(graph, control, None)
            .iter()
            .any(|&i| i != phones && graph[&i].kind == Output)
        {
            return false;
        }
    }
    let mut playback = false;
    for (&source, _) in graph
        .iter()
        .filter(|(id, p)| p.kind == Input && **id != mic)
    {
        let destinations = reach(graph, source, None);
        if destinations.contains(&mute) || destinations.contains(&volume) {
            return false;
        }
        playback |= destinations.contains(&phones);
    }
    playback
}

#[cfg(test)]
mod tests {
    use super::Kind::*;
    use super::*;

    const MUTE: u32 = 0x20009;
    const VOLUME: u32 = 0x2000a;
    const PATH: &[u32] = &[1, 2, MUTE, VOLUME, 5, 6];

    fn sample() -> Graph {
        [
            (1, Input, vec![2]),
            (2, Other, vec![3, MUTE]),
            (3, Output, vec![]),
            (MUTE, Mute, vec![VOLUME]),
            (VOLUME, Volume, vec![5]),
            (4, Input, vec![5]),
            (5, Sum, vec![6]),
            (6, Output, vec![]),
        ]
        .into_iter()
        .map(|(i, kind, outgoing)| (i, Part { kind, outgoing }))
        .collect()
    }
    fn valid(graph: &Graph) -> bool {
        isolated(graph, PATH, (1, 6), (MUTE, VOLUME))
    }

    #[test]
    fn the_advertised_pair_must_be_exclusive_to_the_selected_monitor() {
        let graph = sample();
        assert!(valid(&graph));
        for input in [0, 2, 3, 4, 5, 6] {
            assert!(!isolated(&graph, PATH, (input, 6), (MUTE, VOLUME)));
        }
        for output in [0, 1, 2, 3, 4, 5] {
            assert!(!isolated(&graph, PATH, (1, output), (MUTE, VOLUME)));
        }
        for pair in [(0x20001, 0x20002), (VOLUME, MUTE), (MUTE, 2), (MUTE, MUTE)] {
            assert!(!isolated(&graph, PATH, (1, 6), pair));
        }
        for i in 0..PATH.len() {
            let mut path = PATH.to_vec();
            path.remove(i);
            assert!(!isolated(&graph, &path, (1, 6), (MUTE, VOLUME)));
        }
        let mut reverse = graph;
        reverse.get_mut(&2).unwrap().outgoing = vec![3, VOLUME];
        reverse.get_mut(&VOLUME).unwrap().outgoing = vec![MUTE];
        reverse.get_mut(&MUTE).unwrap().outgoing = vec![5];
        assert!(isolated(
            &reverse,
            &[1, 2, VOLUME, MUTE, 5, 6],
            (1, 6),
            (MUTE, VOLUME)
        ));
    }

    #[test]
    fn reject_missing_reciprocal_evidence_bypass_edges_cycles_or_shared_controls() {
        let graph = sample();
        for (id, p) in &graph {
            for i in 0..p.outgoing.len() {
                let mut bad = graph.clone();
                bad.get_mut(id).unwrap().outgoing.remove(i);
                assert!(!valid(&bad));
            }
            for extra in [*id, 0xffff] {
                let mut bad = graph.clone();
                bad.get_mut(id).unwrap().outgoing.push(extra);
                assert!(!valid(&bad));
            }
        }
        for (id, extra) in [
            (1, 6),
            (2, 5),
            (2, VOLUME),
            (MUTE, 5),
            (VOLUME, 3),
            (4, MUTE),
            (4, 2),
            (5, 3),
            (5, 2),
            (MUTE, VOLUME),
        ] {
            let mut bad = graph.clone();
            bad.get_mut(&id).unwrap().outgoing.push(extra);
            assert!(!valid(&bad), "{id} to {extra}");
        }
        for id in [1, 4, 5, 6, MUTE, VOLUME] {
            let mut bad = graph.clone();
            bad.get_mut(&id).unwrap().kind = Other;
            assert!(!valid(&bad));
        }
    }
}
