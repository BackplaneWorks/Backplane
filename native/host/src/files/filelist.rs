//! `files.list`: a project's files for the Files search. A client gets the first 3,000 and searches those itself at each key; when there
//! are more (`more: true`) it also sends the text (`q`) and the hub searches every file. The whole list is kept for that, as git printed
//! it, and made anew each time a client asks for the list again (it does when the folder on show changes), so a key starts no git.
use super::{find_score::{fold, score_lower}, git};
use std::{path::Path, sync::{Arc, Mutex}};

/// Files a client is given to search itself.
pub const FIRST: usize = 3000;
/// The best matches of a `q`.
const HITS: usize = 200;
/// Files a search outside a repository walks to at most.
const WALK_MAX: usize = 100_000;
/// The lists kept: this many folders and this many bytes in all, the oldest out first.
const KEPT_FOLDERS: usize = 4;
const KEPT_BYTES: usize = 32 << 20;

/// The kept lists, oldest first: folder, and its files NUL-separated.
#[derive(Default)]
struct Kept(Vec<(String, Arc<String>)>);
impl Kept {
    fn get(&self, cwd: &str) -> Option<Arc<String>> { self.0.iter().find(|(c, _)| c == cwd).map(|(_, l)| l.clone()) }
    fn drop_one(&mut self, cwd: &str) { self.0.retain(|(c, _)| c != cwd) }
    fn put(&mut self, cwd: &str, list: Arc<String>) {
        self.drop_one(cwd); self.0.push((cwd.into(), list));
        while self.0.len() > KEPT_FOLDERS || (self.0.len() > 1 && self.bytes() > KEPT_BYTES) { self.0.remove(0); }
    }
    fn bytes(&self) -> usize { self.0.iter().map(|(_, l)| l.capacity()).sum() }
}
static KEPT: Mutex<Kept> = Mutex::new(Kept(Vec::new()));
fn kept() -> std::sync::MutexGuard<'static, Kept> { KEPT.lock().unwrap_or_else(|e| e.into_inner()) }
/// One missing list of a folder made at a time: the keys typed meanwhile use it. A folder's own, so none waits for another project's.
static MAKING: Mutex<Vec<(String, Arc<tokio::sync::Mutex<()>>)>> = Mutex::new(Vec::new());
fn making(cwd: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut g = MAKING.lock().unwrap_or_else(|e| e.into_inner()); g.retain(|(_, m)| Arc::strong_count(m) > 1);
    if let Some((_, m)) = g.iter().find(|(c, _)| c == cwd) { return m.clone() }
    let m = Arc::new(tokio::sync::Mutex::new(())); g.push((cwd.into(), m.clone())); m
}
/// `first` and `search`, off the hub's workers, once the folder has answered.
pub async fn list(cwd: &str, q: &str) -> Result<(Vec<String>, bool), String> {
    let (c, q) = (cwd.to_string(), q.to_string());
    super::reach::apart(cwd, move || async move { if q.trim().is_empty() { first(&c).await } else { search(&c, &q).await.map(|v| (v, false)) } }).await?
}

fn each(list: &str) -> impl Iterator<Item = &str> { list.split('\0').filter(|x| !x.is_empty()) }
/// A list no longer than the most that is kept, cut after a whole path.
fn bounded(mut list: String, max: usize) -> String {
    if list.len() > max { let cut = list.as_bytes()[..max].iter().rposition(|b| *b == 0).unwrap_or(0); list.truncate(cut); }
    list.shrink_to_fit(); list
}
async fn git_list(cwd: &str) -> Result<String, String> {
    let r = git::run_ro(cwd, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).await;
    if r.code == 0 { Ok(r.out) } else { Err(r.out) }
}
async fn walk(cwd: &str, max: usize) -> Vec<String> {
    let cwd = cwd.to_string();
    tokio::task::spawn_blocking(move || walk_files(Path::new(&cwd), max)).await.unwrap_or_default()
}

/// The first files (git's view in a repository: cached and untracked, not ignored; else a bounded walk) and whether there are more.
pub async fn first(cwd: &str) -> Result<(Vec<String>, bool), String> {
    if !git::is_repo(cwd).await? {
        let mut v = walk(cwd, FIRST + 1).await;
        let more = v.len() > FIRST; v.truncate(FIRST);
        kept().drop_one(cwd); // the next search walks anew
        return Ok((v, more))
    }
    let out = git_list(cwd).await?;
    let v: Vec<String> = each(&out).take(FIRST).map(str::to_string).collect();
    let more = each(&out).nth(FIRST).is_some();
    if more { let l = Arc::new(bounded(out, KEPT_BYTES)); kept().put(cwd, l) } else { kept().drop_one(cwd) }
    Ok((v, more))
}

/// The files that match `q` best, of all of them.
pub async fn search(cwd: &str, q: &str) -> Result<Vec<String>, String> {
    let have = kept().get(cwd);
    let list = match have {
        Some(l) => l,
        None => {
            let _one = making(cwd).lock_owned().await;
            let have = kept().get(cwd);
            match have {
                Some(l) => l,
                None => {
                    let all = if git::is_repo(cwd).await? { git_list(cwd).await? } else { walk(cwd, WALK_MAX).await.join("\0") };
                    let l = Arc::new(bounded(all, KEPT_BYTES)); kept().put(cwd, l.clone()); l
                }
            }
        }
    };
    let q = { let mut t = String::new(); fold(q.trim(), &mut t); t };
    Ok(tokio::task::spawn_blocking(move || best(&list, &q, HITS)).await.unwrap_or_default())
}

/// The `max` best matches of a lower-case text, best first (equal ones by path, as the desktop orders them).
fn best(list: &str, q: &str, max: usize) -> Vec<String> {
    let mut low = String::new();
    let mut hits: Vec<(i64, &str)> = each(list).filter_map(|p| {
        fold(p, &mut low);
        score_lower(&low, q).map(|s| (s, p))
    }).collect();
    let by = |a: &(i64, &str), b: &(i64, &str)| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1));
    if hits.len() > max { hits.select_nth_unstable_by(max, by); hits.truncate(max) }
    hits.sort_unstable_by(by);
    hits.into_iter().map(|(_, p)| p.to_string()).collect()
}

/// FileList.cmd outside a repository: files up to eight folders down, not under a hidden folder or node_modules, `max` at most (sorted: find's own order is unspecified).
fn walk_files(root: &Path, max: usize) -> Vec<String> {
    fn go(dir: &Path, rel: &str, depth: usize, max: usize, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut es: Vec<_> = rd.flatten().collect(); es.sort_by_key(|e| e.file_name());
        for e in es {
            if out.len() >= max { return }
            let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
            if name.starts_with('.') { continue }
            let Ok(ft) = e.file_type() else { continue };
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ft.is_dir() { if depth < 8 && name != "node_modules" && !crate::plat::tcc_protected_dir(&e.path()) { go(&e.path(), &p, depth + 1, max, out) } } else if ft.is_file() { out.push(p) }
        }
    }
    let mut v = vec![]; go(root, "", 1, max, &mut v); v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn many(root: &Path, n: usize) {
        std::fs::create_dir_all(root.join("a")).unwrap();
        for i in 0..n { std::fs::write(root.join(format!("a/f{i:05}.txt")), "").unwrap(); }
    }

    #[tokio::test]
    async fn a_file_past_the_first_3000_is_found_and_a_key_lists_nothing_again() {
        for repo in [true, false] {
            let d = crate::plat::tmp::dir("filelist"); many(&d, FIRST); let cwd = d.to_string_lossy().into_owned();
            if repo { assert_eq!(git::run(&cwd, &["init", "-q"]).await.code, 0); }
            // exactly the limit: nothing is cut, nothing kept
            let (v, more) = first(&cwd).await.unwrap(); assert_eq!((v.len(), more), (FIRST, false), "repo {repo}");
            assert!(kept().get(&cwd).is_none());
            std::fs::create_dir_all(d.join("zz")).unwrap(); std::fs::write(d.join("zz/Last_One.rs"), "").unwrap();
            let (v, more) = first(&cwd).await.unwrap(); assert_eq!((v.len(), more), (FIRST, true), "repo {repo}");
            assert_eq!(search(&cwd, " last_one ").await.unwrap(), ["zz/Last_One.rs"], "repo {repo}");
            // the kept list answers: a file made since shows only once the list is asked for again
            std::fs::write(d.join("zz/newer.rs"), "").unwrap();
            assert!(search(&cwd, "newer.rs").await.unwrap().is_empty(), "a key listed the folder again (repo {repo})");
            first(&cwd).await.unwrap();
            assert_eq!(search(&cwd, "newer.rs").await.unwrap(), ["zz/newer.rs"], "repo {repo}");
            // the list gone (a hub restarted, other projects since): made again
            kept().drop_one(&cwd);
            assert_eq!(search(&cwd, "last_one").await.unwrap(), ["zz/Last_One.rs"], "repo {repo}");
            kept().drop_one(&cwd); let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn the_kept_lists_are_bounded() {
        let mut k = Kept::default();
        for i in 0..9 { k.put(&format!("/p{i}"), Arc::new("x\0".repeat(10))); }
        assert_eq!(k.0.len(), KEPT_FOLDERS); assert!(k.get("/p8").is_some() && k.get("/p0").is_none());
        for i in 0..9 { k.put(&format!("/q{i}"), Arc::new("x".repeat(KEPT_BYTES / 3))); assert!(k.bytes() <= KEPT_BYTES); }
        assert_eq!(bounded("aa\0bb\0cc\0".into(), 7), "aa\0bb");
        assert_eq!(bounded("aa\0bb\0".into(), 7), "aa\0bb\0");
    }

    #[test]
    fn a_name_is_found_in_either_spelling_and_given_as_it_is_on_disk() {
        // one letter, or a letter and its mark; Korean as syllables, or as their parts
        for (one, two, typed) in [("Größe.txt", "Gro\u{308}\u{df}e.txt", "GRÖ"), ("한글.md", "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}.md", "한글")] {
            assert_ne!(one, two);
            for on_disk in [one, two] { for q in [typed, one, two] {
                let mut f = String::new(); fold(q, &mut f);
                assert_eq!(best(&format!("a.rs\0d/{on_disk}"), &f, 9), [format!("d/{on_disk}")], "{q:?} in {on_disk:?}");
                assert!(super::super::find_score::fuzzy_score(on_disk, q).is_some());
            } }
        }
    }

    #[test]
    fn the_best_matches_are_the_ones_a_full_sort_gives() {
        let paths: Vec<String> = (0..900).map(|i| format!("d{}/{}motor{i}.rs", i % 7, "x".repeat(i % 11))).chain(["É/Motor.RS".into(), "other.txt".into()]).collect();
        let mut all: Vec<(i64, String)> = paths.iter().filter_map(|p| super::super::find_score::fuzzy_score(p, "motor").map(|s| (s, p.clone()))).collect();
        all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let want: Vec<String> = all.into_iter().take(50).map(|x| x.1).collect();
        let got = best(&paths.join("\0"), "motor", 50);
        assert_eq!(got, want); assert_eq!(got[0], "É/Motor.RS");
    }
}
