//! Hunks of a diff, as git wrote them, and the patches the Diff page's Stage, Unstage and Discard apply: one hunk, or some of its lines.
//!
//! A client never sends patch text. It names the scope it is looking at (`thread`: since the thread began, `unstaged`: the index to the
//! files, `staged`: HEAD to the index), the file, the hunk's id and, for a selection, the indices of the hunk's lines. The hub reads that
//! file's diff again, finds the hunk by its id (a hash of its lines, so a hunk that changed meanwhile is not found and nothing is applied),
//! builds the patch from git's own bytes and gives it to `git apply` (`--check` first): `--cached` for Stage and Unstage, so the files on
//! disk are never touched by them, and the work tree alone for Discard, so what is staged stays staged.
//!
//! The parsing and the patch building are pure and work on bytes (a CRLF file, a Latin-1 file and a path git quoted are applied as they
//! are); the git calls are at the end.
use super::git;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope { Thread, Unstaged, Staged }
impl Scope {
    pub fn of(s: &str) -> Scope { match s { "unstaged" => Scope::Unstaged, "staged" => Scope::Staged, _ => Scope::Thread } }
    pub fn name(self) -> &'static str { match self { Scope::Thread => "thread", Scope::Unstaged => "unstaged", Scope::Staged => "staged" } }
}

/// One hunk: its header line, the ranges it names, and its lines with their first byte (' ', '+', '-', or '\\' for "\ No newline at end of file").
#[derive(Clone, Debug, PartialEq)]
pub struct Hunk { pub header: Vec<u8>, pub o: usize, pub ol: usize, pub n: usize, pub nl: usize, pub body: Vec<Vec<u8>> }
/// One file of a diff: its header lines ("diff --git" first), names, status ("modified", "added", "deleted", "renamed", "copied") and hunks.
#[derive(Clone, Debug, PartialEq)]
pub struct FileDiff { pub head: Vec<Vec<u8>>, pub old: String, pub new: String, pub status: &'static str, pub binary: bool, pub hunks: Vec<Hunk> }
/// A parsed diff; `more`: the files the cap left out (scripts/diff_cap.sh's last line).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Parsed { pub files: Vec<FileDiff>, pub more: usize }

/// A name as git wrote it in a header: `"a/x\ty"` (C-quoted, octal for bytes past ASCII) or plain.
fn unquote(b: &[u8]) -> Vec<u8> {
    if b.len() < 2 || b[0] != b'"' || b[b.len() - 1] != b'"' { return b.to_vec() }
    let (mut o, mut i, s) = (Vec::with_capacity(b.len()), 0, &b[1..b.len() - 1]);
    while i < s.len() {
        if s[i] != b'\\' || i + 1 >= s.len() { o.push(s[i]); i += 1; continue }
        let c = s[i + 1];
        if (b'0'..=b'7').contains(&c) {
            let mut v = 0u32; let mut k = 0;
            while k < 3 && i + 1 + k < s.len() && (b'0'..=b'7').contains(&s[i + 1 + k]) { v = v * 8 + (s[i + 1 + k] - b'0') as u32; k += 1 }
            o.push(v as u8); i += 1 + k; continue
        }
        o.push(match c { b'n' => b'\n', b't' => b'\t', b'r' => b'\r', b'a' => 7, b'b' => 8, b'f' => 12, b'v' => 11, x => x }); i += 2;
    }
    o
}
fn lossy(b: &[u8]) -> String { String::from_utf8_lossy(b).into_owned() }
/// "a/x" or "\"a/x\"" after "--- " / "+++ ": the path without its prefix, None for /dev/null
fn side_path(rest: &[u8]) -> Option<String> {
    let rest = rest.strip_suffix(b"\t").unwrap_or(rest);
    let p = unquote(rest);
    if p == b"/dev/null" { return None }
    Some(lossy(if p.len() > 2 && p[1] == b'/' { &p[2..] } else { &p }))
}
/// "a/P b/P" -> P (a rename takes its names from its own lines, a quoted name from the ---/+++ lines)
fn git_names(rest: &[u8]) -> (String, String) {
    if rest.first() == Some(&b'"') {
        // "a/x" "b/x": the first quoted word
        let mut i = 1; while i < rest.len() && !(rest[i] == b'"' && rest[i - 1] != b'\\') { i += 1 }
        let a = unquote(&rest[..(i + 1).min(rest.len())]); let p = lossy(if a.len() > 2 { &a[2..] } else { &a });
        return (p.clone(), p)
    }
    let h = rest.len().saturating_sub(5) / 2;
    if rest.len() >= 5 && rest.len() % 2 == 1 && rest[2..2 + h] == rest[h + 5..] { let p = lossy(&rest[2..2 + h]); return (p.clone(), p) }
    // names that differ (a rename): the lines below say them; until then the whole text
    (lossy(rest), lossy(rest))
}
fn range(w: &[u8]) -> (usize, usize) {
    let s = lossy(&w[1.min(w.len())..]);
    match s.split_once(',') { Some((a, b)) => (a.parse().unwrap_or(0), b.parse().unwrap_or(0)), None => (s.parse().unwrap_or(0), 1) }
}
/// "@@ -12,3 +14,4 @@ fn x" -> (12, 3, 14, 4)
pub fn header_ranges(l: &[u8]) -> Option<(usize, usize, usize, usize)> {
    let mut ws = l.split(|b| *b == b' ');
    if ws.next()? != b"@@" { return None }
    let (a, b) = (ws.next()?, ws.next()?);
    if a.first() != Some(&b'-') || b.first() != Some(&b'+') { return None }
    let ((o, ol), (n, nl)) = (range(a), range(b));
    Some((o, ol, n, nl))
}

/// The files of a unified diff (`git diff`'s output, capped or not), each line kept to the byte.
pub fn parse(raw: &[u8]) -> Parsed {
    let mut out = Parsed::default();
    let mut cur: Option<FileDiff> = None;
    let (mut ro, mut rn, mut in_hunk) = (0usize, 0usize, false);
    let mut lines: Vec<&[u8]> = raw.split(|b| *b == b'\n').collect();
    if lines.last().map_or(false, |l| l.is_empty()) { lines.pop(); }
    for l in lines {
        if l.starts_with(b"\\ ") && l.ends_with(b" more changed files not shown here") {
            out.more = lossy(l).split(' ').nth(1).and_then(|n| n.parse().ok()).unwrap_or(0); in_hunk = false; continue
        }
        if in_hunk {
            let h = cur.as_mut().and_then(|f| f.hunks.last_mut()).expect("a hunk is open");
            let c = l.first().copied();
            if c == Some(b'\\') { h.body.push(l.to_vec()); continue }
            if ro + rn > 0 {
                match c {
                    // (an editor that strips trailing blanks leaves an empty context line: it is one)
                    Some(b' ') | None => { ro = ro.saturating_sub(1); rn = rn.saturating_sub(1); h.body.push(if l.is_empty() { b" ".to_vec() } else { l.to_vec() }); continue }
                    Some(b'+') => { rn = rn.saturating_sub(1); h.body.push(l.to_vec()); continue }
                    Some(b'-') => { ro = ro.saturating_sub(1); h.body.push(l.to_vec()); continue }
                    _ => {}
                }
            }
            in_hunk = false;
        }
        if l.starts_with(b"diff --git ") {
            if let Some(f) = cur.take() { out.files.push(f) }
            let (a, b) = git_names(&l[11..]);
            cur = Some(FileDiff { head: vec![l.to_vec()], old: a, new: b, status: "modified", binary: false, hunks: vec![] });
            continue
        }
        let Some(f) = cur.as_mut() else { continue };
        if l.starts_with(b"@@ ") {
            if let Some((o, ol, n, nl)) = header_ranges(l) {
                f.hunks.push(Hunk { header: l.to_vec(), o, ol, n, nl, body: vec![] }); ro = ol; rn = nl; in_hunk = true;
            }
            continue
        }
        if !f.hunks.is_empty() { continue }
        f.head.push(l.to_vec());
        if l.starts_with(b"--- ") { if let Some(p) = side_path(&l[4..]) { f.old = p } }
        else if l.starts_with(b"+++ ") { if let Some(p) = side_path(&l[4..]) { f.new = p } }
        else if l.starts_with(b"new file mode") { f.status = "added" }
        else if l.starts_with(b"deleted file mode") { f.status = "deleted" }
        else if l.starts_with(b"rename from ") { f.old = lossy(&unquote(&l[12..])); f.status = "renamed" }
        else if l.starts_with(b"rename to ") { f.new = lossy(&unquote(&l[10..])) }
        else if l.starts_with(b"copy from ") { f.old = lossy(&unquote(&l[10..])); f.status = "copied" }
        else if l.starts_with(b"copy to ") { f.new = lossy(&unquote(&l[8..])) }
        else if l.starts_with(b"Binary files ") || l.starts_with(b"GIT binary patch") { f.binary = true }
    }
    if let Some(f) = cur.take() { out.files.push(f) }
    out
}

/// The cap's stand-in for a file too big to show ("@@ -0,0 +0,0 @@" and one "\ Too big to show here: +A -D lines"): its counts.
pub fn too_big(f: &FileDiff) -> Option<(usize, usize)> {
    let h = f.hunks.first()?;
    if f.hunks.len() != 1 || h.ol + h.nl != 0 { return None }
    let t = lossy(h.body.first()?);
    let rest = t.strip_prefix("\\ Too big to show here: +")?;
    let mut ws = rest.split(' ');
    Some((ws.next()?.parse().ok()?, ws.next()?.strip_prefix('-')?.parse().ok()?))
}

fn fnv(h: &mut u64, b: &[u8]) { for x in b { *h ^= *x as u64; *h = h.wrapping_mul(0x100000001b3) } }
/// A hunk's id in its file: a hash of the file's name and the hunk's lines (not of its header: a hunk above it staged moves its line
/// numbers, and it is still the same hunk), then which one it is among hunks with the same lines. Read from the text as it is shown
/// (lossy UTF-8), so the id a client was given from the capped text names the same hunk in the bytes.
pub fn hunk_ids(f: &FileDiff) -> Vec<String> {
    let mut seen: HashMap<u64, usize> = HashMap::new();
    f.hunks.iter().map(|h| {
        let mut x = 0xcbf29ce484222325u64;
        fnv(&mut x, f.new.as_bytes()); fnv(&mut x, &[0]);
        for l in &h.body { fnv(&mut x, String::from_utf8_lossy(l).as_bytes()); fnv(&mut x, b"\n") }
        let k = seen.entry(x).or_insert(0); *k += 1;
        format!("{x:016x}.{}", *k)
    }).collect()
}

fn is_change(l: &[u8]) -> bool { matches!(l.first(), Some(b'+' | b'-')) }
/// The indices of a hunk's added and removed lines.
pub fn change_lines(h: &Hunk) -> BTreeSet<usize> { h.body.iter().enumerate().filter(|(_, l)| is_change(l)).map(|(i, _)| i).collect() }

/// "--- a/x" from "+++ b/x" and back (a quoted name keeps its quotes): the other side's line of a file that was added or deleted.
fn other_side(line: &[u8], want_old: bool) -> Vec<u8> {
    let rest = &line[4..];
    let (from, to): (&[u8], &[u8]) = if want_old { (b"b/", b"a/") } else { (b"a/", b"b/") };
    let mut o = if want_old { b"--- ".to_vec() } else { b"+++ ".to_vec() };
    if rest.first() == Some(&b'"') && rest[1..].starts_with(from) { o.push(b'"'); o.extend_from_slice(to); o.extend_from_slice(&rest[3..]) }
    else if rest.starts_with(from) { o.extend_from_slice(to); o.extend_from_slice(&rest[2..]) }
    else { o.extend_from_slice(rest) }
    o
}
/// The header of a patch that changes the file's text only (no mode line, no "new file", no "index"): what a hunk or part of one is applied under.
fn plain_head(f: &FileDiff) -> Vec<Vec<u8>> {
    let find = |p: &[u8]| f.head.iter().find(|l| l.starts_with(p) && !l[4..].starts_with(b"/dev/null")).cloned();
    let (old, new) = (find(b"--- "), find(b"+++ "));
    let (old, new) = match (old, new) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => { let b = other_side(&a, false); (a, b) }
        (None, Some(b)) => (other_side(&b, true), b),
        (None, None) => (format!("--- a/{}", f.old).into_bytes(), format!("+++ b/{}", f.new).into_bytes()),
    };
    vec![f.head[0].clone(), old, new]
}

/// The patch for one hunk of `f`, or for the lines of it in `sel` (indices into its body; None: the whole hunk), to be applied forward
/// (Stage) or with `git apply -R` (`reverse`: Unstage, Discard). For part of a hunk the lines left out are made what the target already
/// has: forward, a removed line left out stays (context) and an added one is dropped; in reverse, an added line left out stays and a
/// removed one is dropped. A "\ No newline at end of file" goes with the line before it. None when no change is left to apply.
pub fn build_patch(f: &FileDiff, hunk: usize, sel: Option<&BTreeSet<usize>>, reverse: bool) -> Option<Vec<u8>> {
    let h = f.hunks.get(hunk)?;
    let all = change_lines(h);
    let sel = sel.filter(|s| !all.iter().all(|i| s.contains(i)));
    let (mut body, mut ol, mut nl, mut changes, mut kept_prev): (Vec<Vec<u8>>, usize, usize, usize, bool) = (vec![], 0, 0, 0, true);
    for (i, l) in h.body.iter().enumerate() {
        let picked = sel.map_or(true, |s| s.contains(&i));
        match l.first() {
            Some(b'\\') => { if kept_prev { body.push(l.clone()) } }
            Some(b'+') if picked => { body.push(l.clone()); nl += 1; changes += 1; kept_prev = true }
            Some(b'-') if picked => { body.push(l.clone()); ol += 1; changes += 1; kept_prev = true }
            // left out: there already (context) on the side the patch is applied to, or not part of it at all
            Some(c @ (b'+' | b'-')) => {
                if (*c == b'+') == reverse { let mut x = l.clone(); x[0] = b' '; body.push(x); ol += 1; nl += 1; kept_prev = true } else { kept_prev = false }
            }
            _ => { body.push(l.clone()); ol += 1; nl += 1; kept_prev = true }
        }
    }
    if changes == 0 { return None }
    // A whole hunk of a file added or deleted goes under git's own header (it makes or removes the file). Part of one changes text only,
    // unless applying it is what brings the file into being: an added file staged in part, a deleted one put back in part.
    let creates = (f.status == "added" && !reverse) || (f.status == "deleted" && reverse);
    let head = if (sel.is_none() || creates) && matches!(f.status, "added" | "deleted") { f.head.clone() } else { plain_head(f) };
    let mut o = Vec::new();
    for l in &head { o.extend_from_slice(l); o.push(b'\n') }
    let side = |start: usize, len: usize| if len == 1 { start.to_string() } else { format!("{start},{len}") };
    // a side with no lines names the line before it (git's own rule); a new or emptied file names 0
    let (os, ns) = (if ol == 0 { h.o.saturating_sub(if h.ol == 0 { 0 } else { 1 }) } else { h.o.max(1) }, if nl == 0 { h.n.saturating_sub(if h.nl == 0 { 0 } else { 1 }) } else { h.n.max(1) });
    o.extend_from_slice(format!("@@ -{} +{} @@\n", side(os, ol), side(ns, nl)).as_bytes());
    for l in &body { o.extend_from_slice(l); o.push(b'\n') }
    Some(o)
}
/// The patch for every hunk of a file, under git's own header (Discard of a whole file, undone by applying it forward).
pub fn file_patch(f: &FileDiff) -> Option<Vec<u8>> {
    if f.binary || f.hunks.is_empty() { return None }
    let mut o = Vec::new();
    for l in &f.head { o.extend_from_slice(l); o.push(b'\n') }
    for h in &f.hunks { o.extend_from_slice(&h.header); o.push(b'\n'); for l in &h.body { o.extend_from_slice(l); o.push(b'\n') } }
    Some(o)
}

/// A change in a hunk: the removed and added lines that stand together, and the old side's line they stand at. Two diffs from the same
/// base (base to the files, base to the index) name the same change by the same block, however their hunks are cut.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Block { pub at: usize, pub del: Vec<Vec<u8>>, pub add: Vec<Vec<u8>> }
/// A hunk's blocks, each with the indices of its lines in the body.
pub fn blocks(h: &Hunk) -> Vec<(Block, Vec<usize>)> {
    let mut out: Vec<(Block, Vec<usize>)> = vec![];
    let mut o = if h.ol == 0 { h.o + 1 } else { h.o };
    let mut open = false; let mut last = b' ';
    for (i, l) in h.body.iter().enumerate() {
        match l.first().copied().unwrap_or(b' ') {
            c @ (b'+' | b'-') => {
                if !open { out.push((Block { at: o, del: vec![], add: vec![] }, vec![])); open = true }
                let b = out.last_mut().unwrap();
                if c == b'-' { b.0.del.push(l[1..].to_vec()); o += 1 } else { b.0.add.push(l[1..].to_vec()) }
                b.1.push(i); last = c;
            }
            // no newline at the end: part of the change it follows (a line that only gains its newline is a change)
            b'\\' => { if open { let b = out.last_mut().unwrap(); if last == b'-' { b.0.del.push(l.clone()) } else { b.0.add.push(l.clone()) } b.1.push(i) } }
            _ => { open = false; o += 1; last = b' ' }
        }
    }
    out
}
/// Which of a thread diff's lines are staged already: `index` is the diff from the same base to the index. The answer holds, for each
/// file by its new name, the staged change lines of each hunk.
pub fn staged_lines(shown: &Parsed, index: &Parsed) -> HashMap<String, Vec<BTreeSet<usize>>> {
    let mut have: HashSet<(String, Block)> = HashSet::new();
    for f in &index.files { for h in &f.hunks { for (b, _) in blocks(h) { have.insert((f.new.clone(), b)); } } }
    // a file the index deletes or adds whole: named by old or new, the same either way without renames
    shown.files.iter().map(|f| (f.new.clone(), f.hunks.iter().map(|h| blocks(h).into_iter().filter(|(b, _)| have.contains(&(f.new.clone(), b.clone()))).flat_map(|(_, i)| i).collect()).collect())).collect()
}

// ---- git ----

/// The lines of context a client may ask for (3 by default; 100000 shows the whole file).
pub fn context_of(n: u64) -> u64 { match n { 0 => 3, n if n > 100_000 => 100_000, n => n } }
fn flags(ctx: u64) -> Vec<String> {
    ["-c", "core.quotepath=false", "diff", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/"].iter().map(|s| s.to_string()).chain([format!("-U{}", context_of(ctx))]).collect()
}
fn seq(r: git::Ran) -> Result<String, String> { if r.code == 0 { Ok(r.out.trim().to_string()) } else { Err(format!("error: {}", r.out.trim())) } }
/// The private index a scope's diff is read through (never the thread's snapshot index: a snapshot may be running), held until the diff is read.
async fn scope_index(cwd: &str, thread: &str) -> Result<git::OwnIndex, String> {
    let gd = seq(git::run(cwd, &["rev-parse", "--absolute-git-dir"]).await)?;
    super::syncsafe::keep_out_of_git(&gd);
    let own = git::free_index(format!("{gd}/backplane-{}.rv.index", git::b64url(thread))).await; // a killed hub's lock would fail the add
    git::seed_in(cwd, &gd, &own.idx).await?;
    // files git does not know yet are shown as added: intent-to-add, in the private index only
    // (--ignore-removal: a file deleted on disk stays in this index, so the diff shows it as deleted; without it `add` took the removal
    // into the index and the deletion was no unstaged change any more)
    seq(git::run_idx(cwd, &own.idx, &["add", "-N", "--ignore-removal", "--", ":/"]).await)?;
    Ok(own)
}
/// What a scope's diff is run with: the arguments after the flags, and the private index when it reads one. None: nothing to compare (a
/// thread with no checkpoint yet).
async fn scope_args(cwd: &str, thread: &str, scope: Scope, shown: bool) -> Result<Option<(Vec<String>, Option<git::OwnIndex>)>, String> {
    Ok(Some(match scope {
        Scope::Thread => {
            let base = git::checkpoint_ref(thread, 0);
            if git::run_ro(cwd, &["rev-parse", "--verify", "-q", &base]).await.code != 0 { return Ok(None) }
            let tree = git::snapshot(cwd, thread).await?;
            // the page shows a moved file as a rename, as it always has; a hunk is applied to a file under its own name
            (vec![if shown { "-M".to_string() } else { "--no-renames".to_string() }, base, tree], None)
        }
        Scope::Unstaged => (vec!["--no-renames".into()], Some(scope_index(cwd, thread).await?)),
        Scope::Staged => (vec!["--cached".into(), "--no-renames".into()], None),
    }))
}
/// A scope's diff as the page shows it: through the cap (a file past 64 KB of changes, a diff past 128 KB and more than 150 files are
/// summarised), "" when there is nothing, "error: ..." when git failed.
pub async fn scope_text(cwd: &str, thread: &str, scope: Scope, ctx: u64) -> String {
    git::with_safe_if_needed(cwd, async {
        let (rest, idx) = match scope_args(cwd, thread, scope, true).await { Ok(Some(x)) => x, Ok(None) => return String::new(), Err(e) => return e };
        let mut a = flags(ctx); a.extend(rest); a.push("--".into());
        let av: Vec<&str> = a.iter().map(String::as_str).collect();
        let env: Vec<(&str, &str)> = idx.as_ref().map(|o| ("GIT_INDEX_FILE", o.idx.as_str())).into_iter().collect();
        git::flat(match git::run_capped_env(cwd, &av, &env).await { r if r.code == 0 => Ok(r.out), r => Err(format!("error: {}", r.out.trim())) })
    }).await
}
/// What the Diff page is made of, read from git with nothing asked twice and nothing waiting that need not, at most two git programs at a time:
/// the scope's diff (`scope_text`), for the thread's own changes also `base_to_index`, and `scope_counts`.
pub async fn page_text(cwd: &str, thread: &str, scope: Scope, ctx: u64) -> Result<(String, Option<Vec<u8>>, (usize, usize)), String> {
    let whole = |t: String| if git::failed(&t) { Err(t) } else { Ok(t) };
    if scope != Scope::Thread {
        return git::with_safe_if_needed(cwd, async {
            let (text, counts) = tokio::join!(scope_text(cwd, thread, scope, ctx), scope_counts(cwd));
            Ok((whole(text)?, None, counts))
        }).await
    }
    let base = git::checkpoint_ref(thread, 0);
    let at = format!("{base}^{{tree}}"); let ask = ["rev-parse", "--verify", "-q", at.as_str()];
    let (safe, began) = tokio::join!(git::safe_env(cwd), git::run_ro(cwd, &ask));
    git::with_safe_env(cwd, safe, async {
        if began.code != 0 { return Ok((String::new(), None, scope_counts(cwd).await)) } // no checkpoint yet: nothing to compare
        let (tree, counts) = tokio::join!(git::snapshot(cwd, thread), scope_counts(cwd));
        let tree = tree?;
        if tree == began.out.trim() { return Ok((String::new(), None, counts)) } // the same tree: no diff to make
        // (-M: the page shows a moved file as a rename, as `scope_args`)
        let mut a = flags(ctx); a.extend(["-M".to_string(), base.clone(), tree, "--".into()]);
        let av: Vec<&str> = a.iter().map(String::as_str).collect();
        // which of the thread's changes the index holds already (not worth a second diff past a few megabytes of it)
        let (r, index) = tokio::join!(git::run_capped_env(cwd, &av, &[]), base_to_index(cwd, thread, ctx, None));
        let text = whole(if r.code == 0 { r.out } else { format!("error: {}", r.out.trim()) })?;
        let index = index.ok().filter(|b| b.len() < 4 << 20 && text.contains("diff --git "));
        Ok((text, index, counts))
    }).await
}
/// One file's diff in a scope, whole and to the byte (what a hunk is built from).
pub async fn scope_bytes(cwd: &str, thread: &str, scope: Scope, ctx: u64, path: &str) -> Result<Vec<u8>, String> {
    git::with_safe_if_needed(cwd, async {
        let Some((rest, idx)) = scope_args(cwd, thread, scope, false).await? else { return Ok(vec![]) };
        let mut a = flags(ctx); a.extend(rest); a.push("--".into()); a.push(format!(":(top,literal){path}"));
        let av: Vec<&str> = a.iter().map(String::as_str).collect();
        let env: Vec<(&str, &str)> = idx.as_ref().map(|o| ("GIT_INDEX_FILE", o.idx.as_str())).into_iter().collect();
        git::run_ro_bytes(cwd, &av, &env).await.map_err(|e| format!("error: {e}"))
    }).await
}
/// The diff from where the thread began to the index (all files, or one): what of the thread's changes is staged.
pub async fn base_to_index(cwd: &str, thread: &str, ctx: u64, path: Option<&str>) -> Result<Vec<u8>, String> {
    let base = git::checkpoint_ref(thread, 0);
    let mut a = flags(ctx); a.extend(["--cached".to_string(), "--no-renames".into(), base, "--".into()]);
    if let Some(p) = path { a.push(format!(":(top,literal){p}")) }
    let av: Vec<&str> = a.iter().map(String::as_str).collect();
    git::with_safe_if_needed(cwd, git::run_ro_bytes(cwd, &av, &[])).await.map_err(|e| format!("error: {e}"))
}
/// How many files each scope holds, for the page's scope switch: (unstaged, staged). Untracked files count as unstaged.
/// The repository's own index is read and never written (GIT_OPTIONAL_LOCKS): a snapshot, which has an index of its own, may run beside this.
pub async fn scope_counts(cwd: &str) -> (usize, usize) {
    let r = git::run_ro_env(cwd, &["-c", "core.quotepath=false", "status", "--porcelain=v1", "-uall", "-z"], &[("GIT_OPTIONAL_LOCKS", "0")]).await;
    if r.code != 0 { return (0, 0) }
    let (mut u, mut s) = (0, 0);
    let mut it = r.out.split('\0');
    while let Some(e) = it.next() {
        let b = e.as_bytes(); if b.len() < 3 { continue }
        let (x, y) = (b[0], b[1]);
        if x == b'R' || x == b'C' { it.next(); }   // the old name follows
        if x == b'?' { u += 1; continue }
        if x == b'!' { continue }
        if x != b' ' { s += 1 }
        if y != b' ' { u += 1 }
    }
    (u, s)
}

/// `git apply` of a patch the hub built: checked first, so a patch that does not fit changes nothing. `cached`: the index only; else the
/// files only. From the top of the repository: in a folder below it git leaves out every file outside that folder, and says nothing.
pub async fn apply(cwd: &str, patch: &[u8], cached: bool, reverse: bool) -> Result<(), String> {
    let top = super::snapshot::top_of(cwd).await?;
    let _stays = (!cached).then(|| Stays::new(cwd, top.as_deref().unwrap_or(cwd)));
    let cwd = top.as_deref().unwrap_or(cwd);
    let mut a = vec!["apply", "--whitespace=nowarn"];
    if cached { a.push("--cached") }
    if reverse { a.push("-R") }
    git::with_safe_if_needed(cwd, async {
        let mut check = a.clone(); check.extend(["--check", "-"]);
        let r = git::run_env_in(cwd, &check, &[], patch).await;
        if r.code != 0 { return Err(stale(&r.out)) }
        let mut go = a.clone(); go.push("-");
        let r = git::run_env_in(cwd, &go, &[], patch).await;
        if r.code != 0 { return Err(stale(&r.out)) }
        Ok(())
    }).await
}
/// The project's folder stays while git works from the repository's top: git takes away a folder whose last file went, and spares only the one it
/// was started in. An empty folder in it, which git does not see, keeps it (made again instead, it would be another folder than the one the
/// agent and the terminal stand in).
pub struct Stays(Option<std::path::PathBuf>);
impl Stays {
    pub fn new(folder: impl AsRef<std::path::Path>, top: impl AsRef<std::path::Path>) -> Stays {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if folder.as_ref() == top.as_ref() { return Stays(None) }
        let keep = folder.as_ref().join(format!(".backplane-stays-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        Stays(std::fs::create_dir(&keep).is_ok().then_some(keep))
    }
}
impl Drop for Stays { fn drop(&mut self) { if let Some(k) = &self.0 { let _ = std::fs::remove_dir(k); } } }
fn stale(out: &str) -> String {
    let why = out.lines().map(str::trim).find(|l| l.starts_with("error: ")).map(|l| l[7..].to_string()).unwrap_or_else(|| out.trim().to_string());
    if out.contains("refused") && out.contains("copy") { return out.trim().to_string() }
    format!("That change no longer fits the file (it moved on since this diff was read). Nothing was changed.{}", if why.is_empty() { String::new() } else { format!(" git: {why}") })
}

/// What Discard took away last in each thread, kept so it can be put back: the patch, applied forward to the files.
struct Undo { cwd: String, patch: Vec<u8>, what: String }
static UNDO: std::sync::Mutex<Option<HashMap<String, Undo>>> = std::sync::Mutex::new(None);
fn undo_put(thread: &str, u: Option<Undo>) { let mut g = UNDO.lock().unwrap(); let m = g.get_or_insert_with(HashMap::new); match u { Some(u) => { m.insert(thread.to_string(), u); } None => { m.remove(thread); } } }
/// What Undo would put back in this thread ("" when nothing).
pub fn undo_label(thread: &str) -> String { UNDO.lock().unwrap().as_ref().and_then(|m| m.get(thread)).map(|u| u.what.clone()).unwrap_or_default() }

/// What a request names: the file, the hunk's id ("" for the whole file) and, for part of a hunk, the indices of its lines.
pub struct Target<'a> { pub path: &'a str, pub hunk: &'a str, pub lines: Option<Vec<usize>> }

/// (index only, reverse) for an action in a scope; None when the scope has no such action.
pub fn plan(scope: Scope, action: &str) -> Option<(bool, bool)> {
    match (scope, action) {
        (Scope::Unstaged | Scope::Thread, "stage") => Some((true, false)),
        (Scope::Staged | Scope::Thread, "unstage") => Some((true, true)),
        (Scope::Unstaged | Scope::Thread, "discard") => Some((false, true)),
        _ => None,
    }
}
fn lines_say(h: &Hunk, sel: &BTreeSet<usize>) -> String {
    // the new side's line numbers of what was picked (the old side's for removed lines only)
    let (mut o, mut n) = (h.o, h.n); let (mut lo, mut hi) = (usize::MAX, 0);
    for (i, l) in h.body.iter().enumerate() {
        let c = l.first().copied().unwrap_or(b' ');
        let at = if c == b'-' { o } else { n };
        if sel.contains(&i) && c != b'\\' { lo = lo.min(at); hi = hi.max(at) }
        match c { b'-' => o += 1, b'+' => n += 1, b'\\' => {}, _ => { o += 1; n += 1 } }
    }
    if hi == 0 { String::new() } else if lo == hi { format!("line {lo}") } else { format!("lines {lo}-{hi}") }
}

/// Stage, Unstage or Discard one hunk, part of one, or a whole file, in the scope the person is looking at. Answers what was done
/// ("Staged lines 12-14 of src/a.rs") or why nothing was.
pub async fn act(cwd: &str, thread: &str, scope: Scope, action: &str, ctx: u64, t: &Target<'_>) -> Result<String, String> {
    // one hub git write at a time on a repository (the turn snapshots and the design commits take the same lock): two presses at once, from
    // two devices or a double click, are done one after the other, and the second is judged against what the first left
    let top = super::snapshot::top_of(cwd).await?.unwrap_or_else(|| cwd.to_string());
    let _one = super::snapshot::repo_lock(&top).await;
    act_alone(cwd, thread, scope, action, ctx, t).await
}
async fn act_alone(cwd: &str, thread: &str, scope: Scope, action: &str, ctx: u64, t: &Target<'_>) -> Result<String, String> {
    if action == "undo" { return undo(cwd, thread).await }
    let Some((cached, reverse)) = plan(scope, action) else { return Err(format!("There is nothing to {action} in the {} changes.", scope.name())) };
    if t.path.is_empty() || t.path.split('/').any(|p| p == "..") || t.path.starts_with('/') { return Err("That is not a file of this diff.".into()) }
    let verb = match action { "stage" => "Staged", "unstage" => "Unstaged", _ => "Discarded" };
    // a whole file's Stage and Unstage are git's own (a binary file, a mode change and a rename go with them)
    if t.hunk.is_empty() && cached {
        let spec = format!(":(top,literal){}", t.path);
        let r = if reverse {
            // (a repository with no commit yet has no HEAD to reset to)
            if git::run_ro(cwd, &["rev-parse", "--verify", "-q", "HEAD"]).await.code == 0 { git::run(cwd, &["reset", "-q", "--", &spec]).await } else { git::run(cwd, &["rm", "-q", "--cached", "--", &spec]).await }
        } else { git::run(cwd, &["add", "-A", "--", &spec]).await };
        return if r.code == 0 { Ok(format!("{verb} {}", t.path)) } else { Err(seq(r).unwrap_err()) }
    }
    let raw = scope_bytes(cwd, thread, scope, ctx, t.path).await?;
    let parsed = parse(&raw);
    let Some(f) = parsed.files.iter().find(|f| f.new == t.path || f.old == t.path) else { return Err(format!("{} has no {} changes any more.", t.path, scope.name())) };
    if f.binary { return Err(format!("{} is a binary file: it has no lines to {action}.", t.path)) }
    let (patch, what) = if t.hunk.is_empty() {
        (file_patch(f).ok_or_else(|| format!("{} has no lines to {action}.", t.path))?, t.path.to_string())
    } else {
        let ids = hunk_ids(f);
        let Some(hi) = ids.iter().position(|i| i == t.hunk) else { return Err("That change is no longer in the file as it was shown. The diff was read again.".into()) };
        let h = &f.hunks[hi];
        let all = change_lines(h);
        let mut sel: Option<BTreeSet<usize>> = t.lines.as_ref().map(|v| v.iter().copied().filter(|i| all.contains(i)).collect());
        // since the thread began: what is staged of this hunk already is left out of a Stage, and is all an Unstage takes back
        if scope == Scope::Thread && cached {
            let index = parse(&base_to_index(cwd, thread, ctx, Some(t.path)).await?);
            let staged = staged_lines(&Parsed { files: vec![f.clone()], more: 0 }, &index).remove(&f.new).and_then(|mut v| if hi < v.len() { Some(v.swap_remove(hi)) } else { None }).unwrap_or_default();
            let want: BTreeSet<usize> = sel.clone().unwrap_or_else(|| all.clone()).into_iter().filter(|i| staged.contains(i) == reverse).collect();
            if want.is_empty() { return Err(if reverse { "None of that is staged.".into() } else { "That is staged already.".into() }) }
            sel = Some(want);
        }
        let part = sel.as_ref().filter(|s| s.len() < all.len());
        let what = match part { Some(s) => format!("{} of {}", lines_say(h, s), t.path), None => format!("1 change in {}", t.path) };
        (build_patch(f, hi, sel.as_ref(), reverse).ok_or_else(|| format!("There is nothing to {action} in those lines."))?, what)
    };
    apply(cwd, &patch, cached, reverse).await?;
    // Discard is the one that loses work: kept, so Undo puts it back
    if !cached { undo_put(thread, Some(Undo { cwd: cwd.to_string(), patch, what: format!("{what}") })); }
    Ok(format!("{verb} {what}"))
}
async fn undo(cwd: &str, thread: &str) -> Result<String, String> {
    let Some((ucwd, patch, what)) = UNDO.lock().unwrap().as_ref().and_then(|m| m.get(thread)).map(|u| (u.cwd.clone(), u.patch.clone(), u.what.clone())) else { return Err("There is nothing to undo.".into()) };
    if ucwd != cwd { undo_put(thread, None); return Err("There is nothing to undo.".into()) }
    apply(cwd, &patch, false, false).await.map_err(|e| format!("The discarded lines no longer fit the file, so they were not put back. {e}"))?;
    undo_put(thread, None);
    Ok(format!("Put back {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::git::{proc, Ran};

    const D: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 111..222 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,5 +1,6 @@ fn main() {\n one\n-two\n+TWO\n+two and a half\n three\n four\n five\n@@ -20,3 +21,2 @@\n a\n-b\n c\n";
    fn sel(v: &[usize]) -> BTreeSet<usize> { v.iter().copied().collect() }
    fn text(p: Option<Vec<u8>>) -> String { String::from_utf8(p.expect("a patch")).unwrap() }

    #[test] fn a_diff_is_read_to_the_byte_with_names_status_and_ranges() {
        let p = parse(D.as_bytes());
        assert_eq!(p.files.len(), 1); let f = &p.files[0];
        assert_eq!((f.old.as_str(), f.new.as_str(), f.status, f.binary, f.hunks.len()), ("src/a.rs", "src/a.rs", "modified", false, 2));
        assert_eq!((f.hunks[0].o, f.hunks[0].ol, f.hunks[0].n, f.hunks[0].nl, f.hunks[0].body.len()), (1, 5, 1, 6, 7));
        assert_eq!((f.hunks[1].o, f.hunks[1].ol, f.hunks[1].n, f.hunks[1].nl), (20, 3, 21, 2));
        assert_eq!(text(file_patch(f)), D, "the whole file's patch is git's own text");
        // added, deleted, renamed, binary, a quoted name, the cap's lines
        let q = parse(b"diff --git a/n.txt b/n.txt\nnew file mode 100644\nindex 000..111\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+a\n+b\n\\ No newline at end of file\ndiff --git a/o.txt b/o.txt\ndeleted file mode 100644\n--- a/o.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\ndiff --git a/x y.txt b/z.txt\nsimilarity index 90%\nrename from x y.txt\nrename to z.txt\ndiff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\ndiff --git \"a/t\\tab.txt\" \"b/t\\tab.txt\"\n--- \"a/t\\tab.txt\"\n+++ \"b/t\\tab.txt\"\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/big b/big\n--- a/big\n+++ b/big\n@@ -0,0 +0,0 @@\n\\ Too big to show here: +900 -12 lines\n\\ 4 more changed files not shown here\n");
        let st: Vec<(&str, &str, &str, bool)> = q.files.iter().map(|f| (f.old.as_str(), f.new.as_str(), f.status, f.binary)).collect();
        assert_eq!(st, [("n.txt", "n.txt", "added", false), ("o.txt", "o.txt", "deleted", false), ("x y.txt", "z.txt", "renamed", false), ("i.png", "i.png", "modified", true), ("t\tab.txt", "t\tab.txt", "modified", false), ("big", "big", "modified", false)]);
        assert_eq!(q.files[0].hunks[0].body.len(), 3, "the no-newline note stays with its hunk"); assert_eq!(q.more, 4);
        assert_eq!(too_big(&q.files[5]), Some((900, 12))); assert_eq!(too_big(&q.files[0]), None);
    }
    #[test] fn one_hunk_goes_under_a_plain_header_and_part_of_one_keeps_what_the_target_has() {
        let p = parse(D.as_bytes()); let f = &p.files[0];
        assert_eq!(text(build_patch(f, 1, None, false)), "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -20,3 +21,2 @@\n a\n-b\n c\n");
        // forward (Stage) only "+two and a half": the removed line left out stays, the other added line is not there
        assert_eq!(text(build_patch(f, 0, Some(&sel(&[3])), false)), "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,5 +1,6 @@\n one\n two\n+two and a half\n three\n four\n five\n");
        // reverse (Unstage, Discard) only "-two": the added lines left out are there already, as context
        assert_eq!(text(build_patch(f, 0, Some(&sel(&[1])), true)), "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,7 +1,6 @@\n one\n-two\n TWO\n two and a half\n three\n four\n five\n");
        // context lines and lines out of range are no selection; every change picked is the whole hunk
        assert_eq!(build_patch(f, 0, Some(&sel(&[0, 4, 99])), false), None);
        assert_eq!(build_patch(f, 0, Some(&sel(&[1, 2, 3])), false), build_patch(f, 0, None, false)); assert_eq!(build_patch(f, 7, None, false), None);
    }

    // ---- against a real repository ----
    fn tmp(n: &str) -> crate::plat::tmp::TempStr { crate::plat::tmp::dir_str(&format!("hunks-{n}")) }
    async fn g(cwd: &str, a: &[&str]) -> Ran { proc("git", a, cwd, &[("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t")]).await }
    fn put(d: &str, name: &str, text: &str) { let p = std::path::Path::new(d).join(name); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, text).unwrap() }
    fn get(d: &str, name: &str) -> String { std::fs::read_to_string(std::path::Path::new(d).join(name)).unwrap_or_else(|_| "<gone>".into()) }
    async fn idx(d: &str, name: &str) -> String { let r = g(d, &["show", &format!(":{name}")]).await; if r.code == 0 { r.out } else { "<gone>".into() } }
    fn lines(n: usize) -> String { (1..=n).map(|i| format!("line {i}\n")).collect() }
    // Undo is process-wide and keyed by thread. Give each parallel test repository its own thread.
    fn test_thread(dir: &str) -> &str {
        std::path::Path::new(dir).file_name().unwrap().to_str().unwrap()
    }

    /// A repository with `f.txt` (30 lines) committed, the thread's start captured, then two edits far apart and a new file.
    async fn repo(n: &str) -> crate::plat::tmp::TempStr {
        let d = tmp(n);
        g(&d, &["init", "-q", "-b", "main"]).await; put(&d, "f.txt", &lines(30)); put(&d, "keep.txt", "k\n");
        g(&d, &["add", "-A"]).await; assert_eq!(g(&d, &["commit", "-q", "-m", "start"]).await.code, 0);
        git::checkpoint_capture(&d, test_thread(&d), 0).await.unwrap();
        put(&d, "f.txt", &lines(30).replace("line 3\n", "line three\n").replace("line 27\n", "line 27\nline 27b\n"));
        put(&d, "new.txt", "n1\nn2\nn3\n");
        d
    }
    async fn hunks_of(d: &str, scope: Scope, path: &str) -> (FileDiff, Vec<String>) {
        let p = parse(&scope_bytes(d, test_thread(d), scope, 3, path).await.unwrap());
        let f = p.files.into_iter().next().unwrap_or_else(|| panic!("{path} has no {scope:?} diff")); let ids = hunk_ids(&f); (f, ids)
    }
    fn t<'a>(path: &'a str, hunk: &'a str, lines: Option<Vec<usize>>) -> Target<'a> { Target { path, hunk, lines } }

    #[tokio::test] async fn a_hunk_is_staged_unstaged_and_discarded_without_touching_the_other_side() {
        let d = repo("ops").await;
        let thread = test_thread(&d);
        let (f, ids) = hunks_of(&d, Scope::Unstaged, "f.txt").await; assert_eq!(f.hunks.len(), 2);
        let disk = get(&d, "f.txt");
        // Stage the first hunk: the index has it and only it; the file on disk is as it was
        assert_eq!(act(&d, thread, Scope::Unstaged, "stage", 3, &t("f.txt", &ids[0], None)).await.unwrap(), "Staged 1 change in f.txt");
        let i = idx(&d, "f.txt").await; assert!(i.contains("line three\n") && !i.contains("27b"), "{i}"); assert_eq!(get(&d, "f.txt"), disk);
        // it is now the staged scope's hunk, and no longer the unstaged one's
        let (_, uids) = hunks_of(&d, Scope::Unstaged, "f.txt").await; assert_eq!(uids, vec![ids[1].clone()], "the second hunk kept its id though its lines moved");
        let (sf, sids) = hunks_of(&d, Scope::Staged, "f.txt").await; assert_eq!(sf.hunks.len(), 1);
        // the same request twice: the hunk is gone from that scope, nothing is applied
        assert!(act(&d, thread, Scope::Unstaged, "stage", 3, &t("f.txt", &ids[0], None)).await.unwrap_err().contains("no longer in the file"));
        // Unstage: the index is the commit's again, the disk still untouched
        assert_eq!(act(&d, thread, Scope::Staged, "unstage", 3, &t("f.txt", &sids[0], None)).await.unwrap(), "Unstaged 1 change in f.txt");
        assert_eq!(idx(&d, "f.txt").await, lines(30)); assert_eq!(get(&d, "f.txt"), disk);
        // Discard the second hunk with the first staged: the disk loses 27b, keeps "three"; the index keeps what was staged
        act(&d, thread, Scope::Unstaged, "stage", 3, &t("f.txt", &ids[0], None)).await.unwrap();
        assert_eq!(act(&d, thread, Scope::Unstaged, "discard", 3, &t("f.txt", &ids[1], None)).await.unwrap(), "Discarded 1 change in f.txt");
        assert_eq!(get(&d, "f.txt"), lines(30).replace("line 3\n", "line three\n")); assert!(idx(&d, "f.txt").await.contains("line three"));
        // Undo puts the discarded lines back, once
        assert_eq!(undo_label(thread), "1 change in f.txt");
        assert_eq!(act(&d, thread, Scope::Unstaged, "undo", 3, &t("", "", None)).await.unwrap(), "Put back 1 change in f.txt"); assert_eq!(get(&d, "f.txt"), disk);
        assert!(act(&d, thread, Scope::Unstaged, "undo", 3, &t("", "", None)).await.is_err());
        // an action a scope does not have, and a path outside the repository, are refused before git runs
        assert!(act(&d, thread, Scope::Staged, "discard", 3, &t("f.txt", &sids[0], None)).await.is_err());
        assert!(act(&d, thread, Scope::Unstaged, "stage", 3, &t("../x", "", None)).await.is_err());
    }
    /// Every git call here names a file as `:(top,literal)…` after `--`, so a dash in front is a letter like another.
    #[tokio::test] async fn a_file_with_a_dash_in_front_is_staged_unstaged_and_discarded() {
        let d = repo("dash").await; let thread = test_thread(&d);
        put(&d, "-rf", "a\nb\n"); g(&d, &["add", "--", "-rf"]).await; g(&d, &["commit", "-q", "-m", "dash"]).await;
        put(&d, "-rf", "a\nB\n"); let others = || (get(&d, "f.txt"), get(&d, "keep.txt")); let was = others();
        act(&d, thread, Scope::Unstaged, "stage", 3, &t("-rf", "", None)).await.unwrap(); assert_eq!(idx(&d, "-rf").await, "a\nB\n");
        act(&d, thread, Scope::Staged, "unstage", 3, &t("-rf", "", None)).await.unwrap(); assert_eq!(idx(&d, "-rf").await, "a\nb\n");
        let (_, ids) = hunks_of(&d, Scope::Unstaged, "-rf").await;
        act(&d, thread, Scope::Unstaged, "discard", 3, &t("-rf", &ids[0], None)).await.unwrap(); assert_eq!(get(&d, "-rf"), "a\nb\n");
        act(&d, thread, Scope::Unstaged, "undo", 3, &t("", "", None)).await.unwrap(); assert_eq!(get(&d, "-rf"), "a\nB\n");
        act(&d, thread, Scope::Unstaged, "discard", 3, &t("-rf", "", None)).await.unwrap(); assert_eq!(get(&d, "-rf"), "a\nb\n");
        assert_eq!(others(), was, "no other file is touched");
    }
    #[tokio::test] async fn new_deleted_crlf_and_oddly_named_files() {
        let d = repo("edge").await;
        let thread = test_thread(&d);
        put(&d, "win.txt", "a\r\nb\r\nc\r\n"); put(&d, "sp ace/é t.txt", "x\ny\n"); g(&d, &["add", "win.txt", "sp ace/é t.txt"]).await; g(&d, &["commit", "-q", "-m", "more"]).await;
        put(&d, "win.txt", "a\r\nB\r\nc\r\n"); put(&d, "sp ace/é t.txt", "x\nY\n"); std::fs::remove_file(std::path::Path::new(&*d).join("keep.txt")).unwrap();
        // an untracked file is an unstaged, added file; staging one of its lines makes it in the index with that line
        let (f, ids) = hunks_of(&d, Scope::Unstaged, "new.txt").await; assert_eq!(f.status, "added");
        act(&d, thread, Scope::Unstaged, "stage", 3, &t("new.txt", &ids[0], Some(vec![1]))).await.unwrap(); assert_eq!(idx(&d, "new.txt").await, "n2\n"); assert_eq!(get(&d, "new.txt"), "n1\nn2\nn3\n");
        // the rest of it, then the staged scope holds the whole file; unstaging it all takes the file out of the index, not off the disk
        let (_, ids) = hunks_of(&d, Scope::Unstaged, "new.txt").await; act(&d, thread, Scope::Unstaged, "stage", 3, &t("new.txt", &ids[0], None)).await.unwrap(); assert_eq!(idx(&d, "new.txt").await, "n1\nn2\nn3\n");
        let (_, ids) = hunks_of(&d, Scope::Staged, "new.txt").await; act(&d, thread, Scope::Staged, "unstage", 3, &t("new.txt", &ids[0], None)).await.unwrap(); assert_eq!(idx(&d, "new.txt").await, "<gone>"); assert_eq!(get(&d, "new.txt"), "n1\nn2\nn3\n");
        // discarding an untracked file's hunk removes the file; Undo brings it back
        let (_, ids) = hunks_of(&d, Scope::Unstaged, "new.txt").await; act(&d, thread, Scope::Unstaged, "discard", 3, &t("new.txt", &ids[0], None)).await.unwrap(); assert_eq!(get(&d, "new.txt"), "<gone>");
        act(&d, thread, Scope::Unstaged, "undo", 3, &t("", "", None)).await.unwrap(); assert_eq!(get(&d, "new.txt"), "n1\nn2\nn3\n");
        // CRLF stays CRLF in the index
        let (_, ids) = hunks_of(&d, Scope::Unstaged, "win.txt").await; act(&d, thread, Scope::Unstaged, "stage", 3, &t("win.txt", &ids[0], None)).await.unwrap();
        assert_eq!(String::from_utf8(git::run_stdout_bytes(&d, &["show", ":win.txt"]).await.unwrap()).unwrap(), "a\r\nB\r\nc\r\n");
        // a name with a space and a letter past ASCII
        let (_, ids) = hunks_of(&d, Scope::Unstaged, "sp ace/é t.txt").await; act(&d, thread, Scope::Unstaged, "stage", 3, &t("sp ace/é t.txt", &ids[0], None)).await.unwrap(); assert_eq!(idx(&d, "sp ace/é t.txt").await, "x\nY\n");
        // a deleted file: staged whole by its hunk, put back on disk by Discard in another repository state
        let (f, ids) = hunks_of(&d, Scope::Unstaged, "keep.txt").await; assert_eq!(f.status, "deleted");
        act(&d, thread, Scope::Unstaged, "discard", 3, &t("keep.txt", &ids[0], None)).await.unwrap(); assert_eq!(get(&d, "keep.txt"), "k\n");
        // whole-file Stage and Unstage are git's own, a binary file included
        std::fs::write(std::path::Path::new(&*d).join("b.bin"), [0u8, 159, 146, 150, 0, 1]).unwrap();
        assert_eq!(act(&d, thread, Scope::Unstaged, "stage", 3, &t("b.bin", "", None)).await.unwrap(), "Staged b.bin"); assert!(g(&d, &["ls-files", "b.bin"]).await.out.contains("b.bin"));
        assert_eq!(act(&d, thread, Scope::Staged, "unstage", 3, &t("b.bin", "", None)).await.unwrap(), "Unstaged b.bin"); assert!(!g(&d, &["ls-files", "b.bin"]).await.out.contains("b.bin"));
        assert!(act(&d, thread, Scope::Unstaged, "discard", 3, &t("b.bin", "", None)).await.unwrap_err().contains("binary"));
        assert_eq!(scope_counts(&d).await.1, 2, "win.txt and the oddly named file are staged");
    }
    #[tokio::test] async fn a_lock_a_killed_hub_left_does_not_end_the_unstaged_view() {
        let d = repo("left-lock").await; let thread = test_thread(&d);
        let name = format!("backplane-{}.rv.index", git::b64url(thread)); let gd = std::path::Path::new(&*d).join(".git"); let lock = gd.join(format!("{name}.lock"));
        let want = scope_text(&d, thread, Scope::Unstaged, 3).await; assert!(want.contains("+++ b/f.txt") && want.contains("+++ b/new.txt"), "{want}");
        for old in [false, true] {
            std::fs::write(&lock, "half").unwrap();
            if old { std::fs::OpenOptions::new().write(true).open(&lock).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(700)).unwrap() }
            assert_eq!(scope_text(&d, thread, Scope::Unstaged, 3).await, want, "old lock {old}");
            // staging and unstaging a hunk of it
            let (_, ids) = hunks_of(&d, Scope::Unstaged, "f.txt").await; act(&d, thread, Scope::Unstaged, "stage", 3, &t("f.txt", &ids[0], None)).await.unwrap(); assert!(idx(&d, "f.txt").await.contains("line three\n"));
            let (_, ids) = hunks_of(&d, Scope::Staged, "f.txt").await; act(&d, thread, Scope::Staged, "unstage", 3, &t("f.txt", &ids[0], None)).await.unwrap();
            assert_eq!(lock.exists(), !old, "a held one stays, an old one goes"); let _ = std::fs::remove_file(&lock);
            let left: Vec<String> = std::fs::read_dir(&gd).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(&name)).collect(); assert_eq!(left, [name.clone()], "the view's one index, as before");
        }
    }
    /// A project that is a folder of a repository: the page shows the whole repository, and so do its buttons reach all of it.
    #[tokio::test] async fn a_file_outside_the_projects_folder_is_discarded_staged_and_put_back_too() {
        let d = repo("subfolder").await; let sub = format!("{}/app [x]", &*d); std::fs::create_dir(&sub).unwrap(); put(&d, "app [x]/in.txt", "in\n");
        let thread = test_thread(&d); let (was, new) = (get(&d, "f.txt"), get(&d, "new.txt"));
        for (scope, path, then) in [(Scope::Unstaged, "f.txt", lines(30)), (Scope::Thread, "f.txt", lines(30)), (Scope::Unstaged, "new.txt", "<gone>".into()), (Scope::Unstaged, "app [x]/in.txt", "<gone>".into())] {
            act(&sub, thread, scope, "discard", 3, &t(path, "", None)).await.unwrap(); assert_eq!(get(&d, path), then, "{path} {scope:?}");
            assert!(std::fs::read_dir(&sub).unwrap().flatten().all(|e| e.file_name() == "in.txt"), "the project's folder stays, with nothing of ours in it");
            act(&sub, thread, scope, "undo", 3, &t("", "", None)).await.unwrap();
        }
        assert_eq!((get(&d, "f.txt"), get(&d, "new.txt"), get(&d, "app [x]/in.txt")), (was, new, "in\n".into()));
        let (_, ids) = hunks_of(&sub, Scope::Unstaged, "f.txt").await;
        act(&sub, thread, Scope::Unstaged, "discard", 3, &t("f.txt", &ids[1], None)).await.unwrap(); assert!(!get(&d, "f.txt").contains("27b") && get(&d, "f.txt").contains("line three"));
        act(&sub, thread, Scope::Unstaged, "stage", 3, &t("f.txt", &ids[0], None)).await.unwrap(); assert!(idx(&d, "f.txt").await.contains("line three"));
    }
    #[tokio::test] async fn a_file_that_moved_on_is_refused_whole() {
        let d = repo("stale").await;
        let thread = test_thread(&d);
        let (f, ids) = hunks_of(&d, Scope::Unstaged, "f.txt").await;
        // the patch was built from the diff as read; the file changes under it before it is applied
        let patch = build_patch(&f, 0, None, true).unwrap();
        put(&d, "f.txt", &get(&d, "f.txt").replace("line three\n", "line 3 again\n"));
        let e = apply(&d, &patch, false, true).await.unwrap_err(); assert!(e.starts_with("That change no longer fits the file"), "{e}");
        assert!(get(&d, "f.txt").contains("line 3 again") && get(&d, "f.txt").contains("27b"), "nothing was half applied");
        // and by id: the hunk as it was shown is no longer there
        assert!(act(&d, thread, Scope::Unstaged, "discard", 3, &t("f.txt", &ids[0], None)).await.is_err());
    }

    #[tokio::test] async fn a_temp_file_of_a_write_under_way_is_no_change_to_look_at() {
        let d = crate::files::syncsafe::tests::a_write_under_way("hunks-temps"); let at = d.to_string_lossy().into_owned();
        let text = scope_text(&at, "t1", Scope::Unstaged, 3).await;
        assert!(text.contains("+++ b/a.txt") && text.contains("+++ b/lib.pretty/notes.bp-tmp-x"), "{text}"); assert!(!text.contains("bp-tmp-12-3\n"), "{text}");
    }
}
