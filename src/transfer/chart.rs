//! Mirror only the owner's existing imported chart. Never create a playlist.
use super::*;
use anyhow::ensure;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const GLOBAL: &str = "37i9dQZEVXbMDoHDwVN2tF";
const TITLE: &str = "Top 50 - Global from Spotify";
// Do not publish the private destination URL or change other users' imports.
pub fn target(id: &str) -> bool {
    format!("{:x}", Sha256::digest(id.as_bytes())) == "8876ae89f91748e494a4d12be6237d81d8bfbf8552c24c4e85851309bedd435e"
}

async fn read(api: &Api, id: &str) -> Result<crate::backend::Collection> {
    let p = ytm::playlist(api, id, true, None).await?;
    ensure!(
        target(id) && p.owned && p.title == TITLE && p.id == id,
        "wrong chart destination"
    );
    ensure!(
        p.count.is_none_or(|n| n == p.tracks.len() as u64)
            && p.tracks.len() == p.set_ids.len()
            && p.set_ids.iter().all(|s| s.as_ref().is_some_and(|v| !v.is_empty())),
        "incomplete playlist"
    );
    ensure!(!p.sorts.iter().any(|s| s.on && !s.manual), "select manual playlist order");
    Ok(p)
}

fn ids(p: &crate::backend::Collection) -> Vec<String> {
    p.tracks.iter().map(|t| t.id.clone()).collect()
}

// Plan from the end so each successor is already in position.
fn moves(mut current: Vec<String>, desired: &[String]) -> Result<Vec<Value>> {
    let mut actions = Vec::new();
    for i in (0..desired.len()).rev() {
        let at = current.iter().position(|s| *s == desired[i]).context("missing track")?;
        if current.get(at + 1) == desired.get(i + 1) {
            continue;
        }
        let item = current.remove(at);
        let mut action = json!({"action":"ACTION_MOVE_VIDEO_BEFORE","setVideoId":item});
        let pos = if let Some(next) = desired.get(i + 1) {
            action["movedSetVideoIdSuccessor"] = json!(next);
            current.iter().position(|s| s == next).context("missing successor")?
        } else {
            current.len()
        };
        current.insert(pos, item);
        actions.push(action);
    }
    ensure!(current == desired, "invalid order");
    Ok(actions)
}

async fn resolve(api: &Api, current: &[YtTrack], song: &Track) -> Result<Option<String>> {
    if let Some((hit, true)) = best(current, song) {
        return Ok(Some(hit.id));
    }
    if let Some((hit, true)) = search_song(api, song).await? {
        return Ok(Some(hit.id));
    }
    let choices = candidates(api, song).await?;
    Ok(choices
        .into_iter()
        .find(|(hit, video)| !video && matches(hit, song))
        .map(|(hit, _)| hit.id))
}

fn safe_plan(want: &[String], old: &[String]) -> bool {
    (49..=50).contains(&want.len())
        && want.iter().collect::<HashSet<_>>().len() == want.len()
        && old.iter().collect::<HashSet<_>>().len() == old.len()
        && old.iter().any(|s| want.contains(s))
}

impl Transfer {
    pub async fn sync_global(&self, api: &Api, id: &str) -> Result<bool> {
        let account = api.account().context("signed out")?;
        let epoch = api.epoch();
        let active = || api.epoch() == epoch && !self.running();
        let original = read(api, id).await?;
        let old = ids(&original);
        let cookie = self.cookie();
        let client = spotify::Client::connect(cookie.as_deref(), &self.data_dir).await?;
        let chart = client.playlist(GLOBAL, |_, _| {}).await?;
        ensure!(
            chart.skipped == 0 && chart.tracks.len() == 50 && chart.tracks.iter().all(|s| !s.local),
            "incomplete Spotify chart"
        );
        let mut want = Vec::new();
        for song in &chart.tracks {
            if let Some(found) = resolve(api, &original.tracks, song).await? {
                want.push(found);
            }
        }
        ensure!(safe_plan(&want, &old), "ambiguous chart matches");
        if old == want {
            return Ok(false);
        }
        let added: Vec<_> = want.iter().filter(|s| !old.contains(s)).cloned().collect();
        let mut p = read(api, id).await?;
        ensure!(ids(&p) == old && active(), "playlist or account changed");
        if !added.is_empty() {
            ytm::add_videos_as(api, &account, id, &added, ytm::Duplicates::Skip).await?;
            p = read(api, id).await?;
        }
        let actual = ids(&p);
        ensure!(
            actual.len() == old.len() + added.len() && old.iter().chain(&added).all(|s| actual.contains(s)),
            "playlist changed during sync"
        );
        let sets: Vec<_> = p.set_ids.iter().flatten().cloned().collect();
        let keep: Vec<_> = actual
            .iter()
            .zip(&sets)
            .filter(|(s, _)| want.contains(s))
            .map(|(_, k)| k.clone())
            .collect();
        let ordered = want
            .iter()
            .map(|s| sets[actual.iter().position(|a| a == s).unwrap()].clone())
            .collect::<Vec<_>>();
        let actions = moves(keep, &ordered)?;
        let changed = !actions.is_empty() || !added.is_empty();
        if !actions.is_empty() {
            ensure!(active(), "account changed");
            ytm::order_chart(api, &account, id, actions).await?;
        }
        let stale: Vec<_> = actual
            .iter()
            .zip(&sets)
            .filter(|(s, _)| !want.contains(s))
            .map(|(s, k)| (s.clone(), k.clone()))
            .collect();
        if want.len() < 50 || stale.is_empty() {
            return Ok(changed);
        }
        let check = read(api, id).await?;
        let check_ids = ids(&check);
        ensure!(
            active()
                && check_ids.iter().filter(|s| want.contains(s)).eq(want.iter())
                && check_ids.len() == actual.len()
                && stale.iter().all(|(s, k)| check_ids
                    .iter()
                    .zip(&check.set_ids)
                    .any(|(a, b)| a == s && b.as_ref() == Some(k))),
            "not safe to prune"
        );
        ytm::remove_videos_as(api, &account, id, &stale).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn global_order() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert!(moves(v("a b"), &v("a b")).unwrap().is_empty());
        let m = moves(v("a b c"), &v("c a b")).unwrap();
        assert_eq!(m[0]["setVideoId"], "b");
        assert!(m[0].get("movedSetVideoIdSuccessor").is_none());
        assert_eq!(m[1]["movedSetVideoIdSuccessor"], "b");
        assert!(moves(v("a"), &v("b")).is_err());
    }
    #[test]
    fn global_guards() {
        let mut v: Vec<_> = (0..50).map(|i| i.to_string()).collect();
        assert!(safe_plan(&v, &v[..49]));
        assert!(!safe_plan(&v[..48], &v));
        assert!(!safe_plan(&v, &["other".into()]));
        v[1] = v[0].clone();
        assert!(!safe_plan(&v, &v));
        assert!(!target("another playlist"));
    }

    #[tokio::test]
    #[ignore = "requires a signed-in local profile, reads only"]
    async fn global_read_only() -> Result<()> {
        let dir = PathBuf::from(std::env::var("YTM_DATA_DIR")?);
        let api = Api::new(&dir);
        let id = std::env::var("CHART_ID")?;
        let cookie = vault_cookie(&dir);
        let check = async {
            let client = spotify::Client::connect(cookie.as_deref(), &dir).await?;
            client.playlist(GLOBAL, |_, _| {}).await
        };
        let (a,b) = tokio::join!(read(&api, &id), check);
        println!("destination={:?}, source={:?}", a.as_ref().map(|p|p.tracks.len()).map_err(|_| ()), b.as_ref().map(|p|p.tracks.len()).map_err(|_| ()));
        let (p,chart) = (a?,b?);
        let mut found = Vec::new();
        for song in &chart.tracks {
            if let Some(item) = resolve(&api, &p.tracks, song).await? { found.push(item); }
        }
        println!("matched={}, safe={}",found.len(),safe_plan(&found, &ids(&p)));
        Ok(())
    }
}
