//! Read only local Riot installation records. Never execute Riot Client, read
//! credentials or launch a process. Fixed product/relative executable pairs
//! exclude the client, Vanguard, repair tools and the shared TFT launcher.
use super::*;

struct Product {
    id: &'static str,
    title: &'static str,
    executable: &'static str,
    anchor: &'static str,
}

const PRODUCTS: &[Product] = &[
    Product {
        id: "valorant.live",
        title: "VALORANT",
        executable: "ShooterGame/Binaries/Win64/VALORANT-Win64-Shipping.exe",
        anchor: "VALORANT.exe",
    },
    Product {
        id: "league_of_legends.live",
        title: "League of Legends",
        executable: "Game/League of Legends.exe",
        anchor: "LeagueClient.exe",
    },
    Product {
        id: "bacon.live",
        title: "Legends of Runeterra",
        executable: "Game/LoR.exe",
        anchor: "LoR.exe",
    },
];

// Riot product settings use a top-level YAML scalar. Accept only the ordinary
// path forms we know; do not interpret tags, aliases, commands or nested data.
fn install_path(data: &str) -> Option<PathBuf> {
    let mut paths = data
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| line.strip_prefix("product_install_full_path:"));
    let value = paths.next()?.trim();
    if paths.next().is_some() || value.is_empty() {
        return None;
    }
    let path: String = if value.starts_with('"') {
        serde_json::from_str(value).ok()?
    } else if let Some(value) = value.strip_prefix('\'') {
        let value = value.strip_suffix('\'')?;
        if value.contains('\'') {
            return None;
        }
        value.into()
    } else {
        if value.starts_with(['&', '*', '!', '[', '{', '|', '>']) || value.contains(" #") {
            return None;
        }
        value.into()
    };
    let path = PathBuf::from(path);
    clean(&path).then_some(path)
}

fn game(product: &Product, dir: PathBuf) -> Option<Install> {
    if !folder(&dir) {
        return None;
    }
    let alternate = (product.id == "bacon.live").then(|| dir.join("LoR.exe"));
    let file = std::iter::once(dir.join(product.executable))
        .chain(alternate)
        .find(|file| {
            clean(file) && file.parent().is_some_and(folder) && ordinary(file) && file.is_file()
        })?;
    // Some releases ship local images beside the install. Only exact known
    // image names are considered, and the normal bounded artwork cache decodes them.
    let cover = ["cover.jpg", "cover.png", "header.jpg", "header.png"]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| clean(path) && ordinary(path) && path.is_file());
    Some(Install {
        title: product.title.into(),
        store: "Riot Games",
        identity: Identity::Riot(product.id),
        folder: dir,
        executable: Some(file.clone()),
        cover,
        icon: Some(file),
    })
}

pub(super) fn scan(results: &mut Results, root: &Path) {
    if !folder(root) {
        return;
    }
    let metadata = root.join("Metadata");
    // The client install index contains directory or application-path keys.
    // Values point at the launcher and never identify a game executable.
    let index = read(&root.join("RiotClientInstalls.json")).and_then(|data| {
        serde_json::from_str::<serde_json::Value>(data.trim_start_matches('\u{feff}')).ok()
    });
    let anchors = index
        .as_ref()
        .and_then(|value| value.get("associated_client"))
        .and_then(serde_json::Value::as_object);
    for product in PRODUCTS {
        let dir = metadata.join(product.id);
        let mut candidates = BTreeSet::new();
        if folder(&dir)
            && let Some(data) = read(&dir.join(format!("{}.product_settings.yaml", product.id)))
            && let Some(path) = install_path(&data)
        {
            candidates.insert(path);
        }
        if let Some(anchors) = anchors {
            for path in anchors.keys().take(256).map(Path::new).filter(|p| clean(p)) {
                // Both directory keys and executable keys occur in local records.
                // A directory must still contain the exact playable product binary.
                if folder(path) {
                    candidates.insert(path.to_owned());
                } else if path
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case(product.anchor))
                    && let Some(parent) = path.parent()
                {
                    candidates.insert(parent.to_owned());
                    // Older LoR index records can name Game/LoR.exe.
                    if product.id == "bacon.live"
                        && parent
                            .file_name()
                            .is_some_and(|n| n.eq_ignore_ascii_case("Game"))
                        && let Some(root) = parent.parent()
                    {
                        candidates.insert(root.to_owned());
                    }
                }
            }
        }
        for dir in candidates {
            if results.games.len() >= MAX_GAMES {
                results.truncated = true;
                return;
            }
            if let Some(game) = game(product, dir) {
                results.games.push(game);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn riot_metadata_and_index_find_real_game_not_shared_client() -> Result<()> {
        let (_temp, root) = super::super::tests::temp()?;
        let riot = root.join("Riot Games");
        let dir = root.join("VALORANT/live");
        let target = dir.join(PRODUCTS[0].executable);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::write(&target, b"fixture")?;
        let metadata = riot.join("Metadata/valorant.live");
        fs::create_dir_all(&metadata)?;
        fs::write(
            metadata.join("valorant.live.product_settings.yaml"),
            format!(
                "product_install_full_path: {}\n",
                serde_json::to_string(&dir)?
            ),
        )?;
        let anchor = dir.join("VALORANT.exe");
        let league = root.join("League of Legends");
        let league_target = league.join(PRODUCTS[1].executable);
        fs::create_dir_all(league_target.parent().unwrap())?;
        fs::write(&league_target, b"fixture")?;
        let client = root.join("RiotClientServices.exe");
        fs::write(&client, b"fixture")?;
        fs::write(
            riot.join("RiotClientInstalls.json"),
            serde_json::to_vec(&serde_json::json!({
                "associated_client": {
                    (anchor.to_string_lossy().to_string()): client,
                    (dir.to_string_lossy().to_string()): "ignored",
                    (league.to_string_lossy().to_string()): "ignored",
                    (root.join("Vanguard.exe").to_string_lossy().to_string()): "ignored"
                }
            }))?,
        )?;
        let mut results = Results::default();
        scan(&mut results, &riot);
        scan(&mut results, &riot);
        results.finish();
        assert_eq!(results.games.len(), 2);
        let valorant = results
            .games
            .iter()
            .find(|g| g.title == "VALORANT")
            .unwrap();
        assert_eq!(valorant.executable.as_ref(), Some(&target));
        assert_eq!(valorant.icon.as_ref(), Some(&target));
        assert_eq!(valorant.identity, Identity::Riot("valorant.live"));
        assert!(results.games.iter().any(|g| {
            g.identity == Identity::Riot("league_of_legends.live")
                && g.executable.as_ref() == Some(&league_target)
        }));
        fs::remove_file(target)?;
        let mut stale = Results::default();
        scan(&mut stale, &riot);
        stale.finish();
        assert_eq!(stale.games.len(), 1);
        assert_eq!(
            stale.games[0].identity,
            Identity::Riot("league_of_legends.live")
        );
        Ok(())
    }

    #[test]
    fn invalid_or_duplicate_path_fields_are_not_followed() {
        for input in [
            "product_install_full_path: ../game",
            "product_install_full_path: *alias",
            "product_install_full_path: !command foo",
            "nested:\n  product_install_full_path: /game",
            "product_install_full_path: /game\nproduct_install_full_path: /other",
        ] {
            assert!(install_path(input).is_none());
        }
    }
}
