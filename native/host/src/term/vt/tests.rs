//! test/vt_test, line for line (same names, same expected strings).
use super::*;

const E: &str = "\x1b";
fn feed(mut v: Vt, s: &str) -> Vt { v.feed(s.as_bytes()); v }
fn run(c: usize, r: usize, s: &str) -> Vt { feed(Vt::new(c, r), s) }
fn text(l: &VLine) -> String { l.runs.iter().map(|r| r.text.as_str()).collect() }
fn screen(v: &Vt) -> String { v.lines(0).iter().map(text).collect::<Vec<_>>().join("|") }
fn cur(v: &Vt) -> String { let c = v.cursor(); format!("{},{}{}", c.x, c.y, c.visible as u8) }
fn bytes(b: &[u8]) -> String { b.iter().map(|&x| if x == 27 { "^[".to_string() } else if x < 32 || x >= 127 { format!("<{x}>") } else { (x as char).to_string() }).collect() }
fn eq(name: &str, got: String, want: &str) { assert_eq!(got, want, "{name}") }

#[test] fn vt_text_and_wrap() {
    let d40 = "0123456789012345678901234567890123456789"; let d100 = format!("{d40}{d40}01234567890123456789");
    eq("vt text", screen(&run(10, 3, "hi")), "hi||");
    let wrap = run(10, 3, "hello world!");
    eq("vt wrap", screen(&wrap), "hello worl|d!|"); eq("vt wrap cursor", cur(&wrap), "2,11");
    eq("vt pending wrap", cur(&run(5, 2, "abcde")), "4,01");
    eq("vt pending wrap cr", screen(&run(5, 2, "abcde\r\nf")), "abcde|f");
    eq("vt long wrap", screen(&run(40, 3, &d100)), &format!("{d40}|{d40}|01234567890123456789"));
    eq("vt long wrap cursor", cur(&run(40, 3, &d100)), "20,21");
    eq("vt long scroll", screen(&run(40, 2, &d100)), &format!("{d40}|01234567890123456789"));
    eq("vt long after wrap", screen(&feed(run(40, 2, d40), d40)), &format!("{d40}|{d40}"));
    eq("vt long nowrap", screen(&run(40, 2, &format!("{E}[?7l{d40}abcdefghij"))), "012345678901234567890123456789012345678j|");
    eq("vt long insert", screen(&run(40, 1, &format!("abc\r{E}[4h{d40}"))), d40);
    eq("vt long insert keeps", screen(&run(40, 1, &format!("abc\r{E}[4h0123456789012345678901234567890123"))), "0123456789012345678901234567890123abc");
    eq("vt long mid row", screen(&run(40, 2, &format!("ab{E}[31m{d40}"))), "ab01234567890123456789012345678901234567|89");
    eq("vt crlf", screen(&run(10, 3, "ab\r\ncd")), "ab|cd|"); eq("vt lf keeps column", screen(&run(10, 3, "ab\ncd")), "ab|  cd|");
    eq("vt backspace", screen(&run(10, 1, "abc\u{8}\u{8}X")), "aXc"); eq("vt tab", screen(&run(20, 1, "a\tb")), "a       b");
}
#[test] fn vt_cursor_and_erase() {
    eq("vt cup", screen(&run(5, 3, &format!("{E}[2;3HX"))), "|  X|");
    eq("vt cursor moves", screen(&run(6, 3, &format!("{E}[3;3H{E}[AU{E}[2DL{E}[BD{E}[CR"))), "| LU|  D R");
    eq("vt cha vpa", screen(&run(6, 3, &format!("{E}[4GA{E}[3dB"))), "   A||    B");
    eq("vt cursor clamps", cur(&run(5, 3, &format!("{E}[99;99H"))), "4,21");
    eq("vt el 0", screen(&run(10, 1, &format!("abcdef{E}[1;3H{E}[K"))), "ab");
    eq("vt el 1", screen(&run(10, 1, &format!("abcdef{E}[1;3H{E}[1K"))), "   def");
    eq("vt el 2", screen(&run(10, 1, &format!("abcdef{E}[2K"))), "");
    eq("vt ed 0", screen(&run(5, 3, &format!("aaa\r\nbbb\r\nccc{E}[2;2H{E}[J"))), "aaa|b|");
    eq("vt ed 1", screen(&run(5, 3, &format!("aaa\r\nbbb\r\nccc{E}[2;2H{E}[1J"))), "|  b|ccc");
    eq("vt ed 2", screen(&run(5, 3, &format!("aaa\r\nbbb{E}[2J"))), "||");
    eq("vt ich", screen(&run(10, 1, &format!("abcdef\r{E}[2@"))), "  abcdef");
    eq("vt dch", screen(&run(10, 1, &format!("abcdef\r{E}[2P"))), "cdef");
    eq("vt ech", screen(&run(10, 1, &format!("abcdef\r{E}[2X"))), "  cdef");
    eq("vt il", screen(&run(5, 3, &format!("a\r\nb\r\nc{E}[2;1H{E}[L"))), "a||b");
    eq("vt dl", screen(&run(5, 3, &format!("a\r\nb\r\nc{E}[1;1H{E}[M"))), "b|c|");
    eq("vt scroll", screen(&run(5, 3, "1\r\n2\r\n3\r\n4")), "2|3|4");
    eq("vt ri", screen(&run(5, 3, &format!("1\r\n2{E}[H{E}M0"))), "0|1|2");
}
#[test] fn vt_regions_and_screens() {
    let rs = run(10, 5, &format!("a\r\nb\r\nc\r\nd\r\ne{E}[2;4r{E}[4;1H\n\nX")); eq("vt scroll region", screen(&rs), "a|d||X|e");
    eq("vt su", screen(&run(5, 3, &format!("1\r\n2\r\n3{E}[S"))), "2|3|"); eq("vt sd", screen(&run(5, 3, &format!("1\r\n2\r\n3{E}[T"))), "|1|2");
    let top = run(5, 4, &format!("{E}[1;3ra\r\nb\r\nc\r\nd")); eq("vt region at top", screen(&top), "b|c|d|"); eq("vt region at top history", top.history().to_string(), "1");
    eq("vt origin mode", screen(&run(5, 4, &format!("{E}[2;3r{E}[?6h{E}[1;1HX"))), "|X||");
    eq("vt cnl", screen(&run(5, 2, &format!("ab{E}[Ec"))), "ab|c");
    eq("vt alt 47", screen(&run(5, 1, &format!("m{E}[?47hx{E}[?47l"))), "m");
    eq("vt da2", bytes(run(10, 1, &format!("{E}[>c")).replies()), "^[[>1;10;0c");
    let alt1 = run(10, 3, &format!("main{E}[?1049h{E}[2;2Halt")); let alt2 = feed(run(10, 3, &format!("main{E}[?1049h{E}[2;2Halt")), &format!("{E}[?1049l"));
    eq("vt alt screen", screen(&alt1), "| alt|"); eq("vt alt restore", screen(&alt2), "main||"); eq("vt alt cursor", cur(&alt2), "4,01"); assert!(alt1.alt());
}
#[test] fn vt_keys_and_paste() {
    let plain = Vt::new(10, 2); let app = run(10, 2, &format!("{E}[?1h{E}[?2004h"));
    let k = |v: &Vt, ks, t, m| bytes(&v.key(ks, t, m));
    eq("vt key kp enter", k(&plain, 65421, 13, 0), "<13>"); eq("vt key return", k(&plain, 65293, 13, 0), "<13>"); eq("vt key backspace", k(&plain, 65288, 8, 0), "<127>");
    eq("vt key up", k(&plain, 65362, 0, 0), "^[[A"); eq("vt key up app", k(&app, 65362, 0, 0), "^[OA"); eq("vt key shift up", k(&plain, 65362, 0, 1), "^[[1;2A");
    eq("vt key ctrl right", k(&plain, 65363, 0, 4), "^[[1;5C"); eq("vt key ctrl c", k(&plain, 99, 99, 4), "<3>"); eq("vt key ctrl c text", k(&plain, 99, 3, 4), "<3>");
    eq("vt key alt x", k(&plain, 120, 120, 8), "^[x"); eq("vt key text", k(&plain, 233, 233, 0), "<195><169>");
    eq("vt key f1", k(&plain, 65470, 0, 0), "^[OP"); eq("vt key f5", k(&plain, 65474, 0, 0), "^[[15~"); eq("vt key delete", k(&plain, 65535, 0, 0), "^[[3~");
    eq("vt key pgup ctrl", k(&plain, 65365, 0, 4), "^[[5;5~"); eq("vt key backtab", k(&plain, 65056, 0, 1), "^[[Z"); eq("vt key tab", k(&plain, 65289, 9, 0), "<9>");
    eq("vt key escape", k(&plain, 65307, 27, 0), "^["); eq("vt key shift", k(&plain, 65505, 0, 1), "");
    eq("vt paste", bytes(&plain.paste("a\nb\r\nc")), "a<13>b<13>c"); eq("vt paste bracketed", bytes(&app.paste("x\x1by")), "^[[200~xy^[[201~");
}
#[test] fn bounded() {
    let mut v = Vt::new(100000, 100000); assert!(v.cols() <= MAX_COLS && v.rows() <= MAX_ROWS);
    for _ in 0..5000 { v.feed(b"line\r\n") } assert!(v.history() <= SCROLLBACK);
    v.feed(format!("{E}]0;{}\x07", "x".repeat(100000)).as_bytes()); assert!(v.title().len() <= OSC_MAX);
    for _ in 0..5000 { v.feed(format!("{E}[6n").as_bytes()) } assert!(v.replies().len() <= 4096);
}

/// Recorded from a pty: `ls --color -la`, `grep --color -n` and two lines of a coloured flood (256 and true colour, wide characters).
const FLOOD: &str = concat!(
    "drwxrwxr-x 3 1000 4096 12 \x1b[0m\x1b[01;34m.\x1b[0m\r\n",
    "drwxrwxr-x 4 1000 4096 12 \x1b[01;34m..\x1b[0m\r\n",
    "-rw-rw-r-- 1 1000    8 12 \x1b[01;31ma.tar\x1b[0m\r\n",
    "-rwxr-xr-x 1 1000    8 12 \x1b[01;32mrun.sh\x1b[0m\r\n",
    "drwxrwxr-x 2 1000 4096 12 \x1b[01;34msrc\x1b[0m\r\n",
    "\x1b[35m\x1b[Knotes.txt\x1b[m\x1b[K\x1b[36m\x1b[K:\x1b[m\x1b[K\x1b[32m\x1b[K1\x1b[m\x1b[K\x1b[36m\x1b[K:\x1b[m\x1b[Kred \x1b[01;31m\x1b[Kfox\x1b[m\x1b[K\r\n",
    "\x1b[35m\x1b[Krun.sh\x1b[m\x1b[K\x1b[36m\x1b[K:\x1b[m\x1b[K\x1b[32m\x1b[K1\x1b[m\x1b[K\x1b[36m\x1b[K:\x1b[m\x1b[Kred \x1b[01;31m\x1b[Kfox\x1b[m\x1b[K\r\n",
    "\x1b[31m000000000\x1b[0m \x1b[4;38;5;197muickbro\x1b[0m \x1b[1;38;5;60mickbr\x1b[0m \x1b[4;38;5;70mckbrow\x1b[0m \x1b[1;38;5;39mickbrown\x1b[0m \x1b[48;5;20m | \x1b[0m \x1b[38;2;95;135;0mcafé\x1b[0m │ 漢字\r\n",
    "\x1b[32m000000001\x1b[0m \x1b[4;38;5;56muickbr\x1b[0m \x1b[48;5;21m | \x1b[0m \x1b[38;2;95;135;1mcafé\x1b[0m │ 漢字\r\n",
);
fn last(v: &Vt) -> String { let c = v.cursor(); text(&v.lines(0)[c.y]) }
/// Output cut anywhere, right after an ESC too, then the tty's echo of Ctrl-C or Ctrl-Z and a prompt with no colours: the prompt is on the screen.
#[test] fn a_prompt_after_ctrl_c_shows_wherever_the_output_was_cut() {
    for cut in 0..=FLOOD.len() { for echo in ["^C\r\n", "^C\n\r", "^Z\r\n[1]+  Stopped                 sh gen\r\n"] {
        let mut v = Vt::new(100, 6); v.feed(&FLOOD.as_bytes()[..cut]); v.feed(echo.as_bytes()); v.feed(b"$ echo hello\r\nhello\r\n$ ");
        let l = v.lines(0); let y = v.cursor().y;
        assert_eq!([0, 1, 2].map(|k| text(&l[y - k]).trim_end().to_string()), ["$", "hello", "$ echo hello"], "cut at {cut}, {echo:?}: {}", screen(&v));
    } }
    // a program that takes the Ctrl-C and prints on: its next colour ends the string
    assert_eq!(last(&run(20, 2, "a\x1b^C\x1b[31mred")), "ared");
}
/// The 14 sequences of the bug: what is drawn. Only `ESC ^` differs from before, and only at a line break or an escape sequence.
#[test] fn strings_and_what_ends_them() {
    for (s, want) in [("A^B", "A^B|"), ("A\x1b^B", "A|"), ("A\x1b^x\x1b[0mB", "AB|"), ("A\x1b^x\r\nB", "A|B"), ("A\x1b^x\x07B", "A|"), ("A\x1b^x\x18B", "AB|"), ("A\x1b^x\x1aB", "AB|"),
        ("A\x1b^x\x1b\\B", "AB|"), ("A\x1b^x\x1bcB", "B|"), ("A\x1b_B", "A|"), ("A\x1bXB", "A|"), ("A\x1bPB", "A|"), ("A\x1b\x1b[0mB", "AB|"), ("A\x1b[3^CB", "ACB|"),
        ("A\x1b_x\x1b[0mB", "A|"), ("A\x1bXx\r\nB", "A|"), ("A\x1bPx\x1b[0m\r\nB", "A|")] { eq(&format!("{s:?}"), screen(&run(10, 2, s)), want) }
}
/// A string that is ended stays hidden, however the bytes are cut into reads.
#[test] fn an_ended_string_is_never_drawn() {
    let kitty = "\x1b_Ga=T,f=100,m=1;iVBORw0KGgoAAAANSUhEUg\r\nAAAAUA\x1b\\\x1b_Gm=0;AAAFCAYAAACNbyblAAAA\x1b\\";
    let sixel = "\x1bP0;0;8q\"1;1;12;12#0;2;0;0;0#1;2;100;0;0\r\n#1!12~-\r\n#1!12~-\x1b\\";
    let tmux = "\x1bPtmux;\x1b\x1b]2;inner\x07\x1b\x1b[31mred\r\ntext\x1b\\"; let ask = "\x1bP$qm\x1b\\\x1bP+q544e\x1b\\";
    for (name, s) in [("kitty", kitty), ("sixel", sixel), ("tmux", tmux), ("decrqss", ask), ("pm", "\x1b^a message\x1b\\"), ("sos", "\x1bXa\r\nb\x1b\\"), ("apc", "\x1b_title\x1b\\")] {
        let all = format!("A{s}B"); let b = all.as_bytes();
        for cut in 0..=b.len() {
            let mut v = Vt::new(20, 3); v.feed(&b[..cut]); v.feed(&b[cut..]);
            eq(&format!("{name} cut at {cut}"), screen(&v), "AB||"); assert_eq!((v.title(), v.replies().len(), cur(&v)), ("", 0, "2,01".into()), "{name} cut at {cut}");
        }
        let mut v = Vt::new(20, 3); for x in b { v.feed(&[*x]) } eq(name, screen(&v), "AB||");
    }
}
