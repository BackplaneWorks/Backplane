//! When an animated picture is drawn (vendor/gpui `src/elements/img.rs`): each frame shows on the screen frame it showed on when the window was
//! drawn again on every one, and between two frames nothing is drawn.
#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use gpui::*;
    use std::{cell::RefCell, rc::Rc, sync::Arc, time::{Duration, Instant}};

    /// Frame `i` is `i + 1` px wide: a picture's width tells its frame.
    fn animation(delays: &[u32]) -> Arc<RenderImage> {
        let frame = |(i, ms): (usize, &u32)| image::Frame::from_parts(image::RgbaImage::new(i as u32 + 1, 1), 0, 0, image::Delay::from_numer_denom_ms(*ms, 1));
        Arc::new(RenderImage::new(delays.iter().enumerate().map(frame).collect::<Vec<_>>()))
    }

    struct Pictures { all: Vec<Arc<RenderImage>>, shown: bool, draws: usize, frames: Rc<RefCell<Vec<usize>>> }
    impl Render for Pictures {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.draws += 1;
            let all = if self.shown { &self.all[..] } else { &[] };
            div().flex().items_start().children(all.iter().enumerate().map(|(i, p)| {
                let frames = self.frames.clone();
                let look = move |b: Bounds<Pixels>, _: &mut Window, _: &mut App| frames.borrow_mut()[i] = f32::from(b.size.width).round() as usize - 1;
                div().relative().flex_shrink_0().child(img(p.clone()).id(i)).child(canvas(look, |_, _, _, _| {}).absolute().size_full())
            }))
        }
    }

    /// A picture that comes this much too late starts its delay anew (`MAX_BEHIND` in img.rs). A 10 ms GIF gets there on every screen: each picture
    /// waits for the next screen frame, and the slower those come, the sooner and the more often it starts anew, one screen frame later each time.
    const BEHIND: Duration = Duration::from_secs(1);

    /// The frame on show after each of `ticks`, the screen frames as they really came, by the rule of before: every screen frame draws, shows the
    /// frame it has, then steps once if that frame's delay is over. `opened`: the first draw.
    fn drawn_every_time(delays: &[u32], opened: Instant, ticks: &[Instant]) -> Vec<usize> {
        let (mut frame, mut since, mut new) = (0, opened, false);
        ticks.iter().map(|t| {
            let (shown, delay) = (frame, Duration::from_millis(delays[frame] as u64));
            if std::mem::take(&mut new) && *t > since + delay + BEHIND { since = *t }
            if delays.len() > 1 && *t - since >= delay { frame = (frame + 1) % delays.len(); since += delay; new = true }
            shown
        }).collect()
    }
    /// The screen frames at which another picture came, with that picture (the window opens on the first one).
    fn changes(frames: &[usize]) -> Vec<(usize, usize)> { frames.iter().enumerate().filter(|(i, f)| **f != if *i == 0 { 0 } else { frames[i - 1] }).map(|(i, f)| (i, *f)).collect() }
    /// The window stands still before this screen frame.
    const STALL: usize = 90;

    const CASES: &[(&str, &[&[u32]])] = &[
        ("20 ms", &[&[20; 5]]), ("40 ms", &[&[40; 5]]), ("100 ms", &[&[100; 5]]), ("500 ms", &[&[500; 5]]),
        ("0 ms", &[&[0; 5]]), ("10 ms", &[&[10; 5]]), ("uneven", &[&[30, 200, 70, 20, 110]]), ("one frame", &[&[100]]),
        ("two together", &[&[40; 5], &[70; 4]]), ("the same twice", &[&[100; 5], &[100; 5]]),
    ];

    #[test]
    #[ignore = "run by a_frame_shows_when_it_did_and_nothing_is_drawn_between, in a process of its own"]
    fn frames() {
        gpui::enable_headless_windows();
        Application::headless().run(|cx| {
            cx.spawn(async move |cx| {
                let mut bad = Vec::new();
                // a timer runs from when the timer thread has it, and on a busy machine that thread itself starts some 50 ms late: only once it is up
                cx.background_executor().timer(Duration::from_millis(1)).await;
                let windows: Vec<_> = CASES.iter().map(|(_, delays)| {
                    let frames = Rc::new(RefCell::new(vec![0; delays.len()]));
                    let view = Pictures { all: delays.iter().map(|d| animation(d)).collect(), shown: true, draws: 0, frames: frames.clone() };
                    let window = cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| view)).unwrap()).unwrap();
                    (window, HeadlessScreen::last().unwrap(), frames, Instant::now())
                }).collect();
                // the main thread is busy after the first draw: a delay runs from the draw all the same, not from when the thread is free
                std::thread::sleep(Duration::from_millis(60));
                let draws = |cx: &mut AsyncApp| windows.iter().map(|w| w.0.update(cx, |v, _, _| v.draws).unwrap()).collect::<Vec<_>>();
                let tick = async |cx: &mut AsyncApp| {
                    cx.background_executor().timer(Duration::from_micros(16_667)).await;
                    let now = Instant::now();
                    for w in &windows { w.1.refresh(1, false); }
                    now
                };
                let (mut ticks, mut seen) = (Vec::new(), vec![Vec::new(); windows.len()]);
                let before = draws(cx);
                while ticks.len() < 180 {
                    if ticks.len() == STALL { std::thread::sleep(Duration::from_millis(300)) }
                    ticks.push(tick(cx).await);
                    for (s, w) in seen.iter_mut().zip(&windows) { s.push(w.2.borrow().clone()) }
                }
                for (i, (name, delays)) in CASES.iter().enumerate() {
                    let n = draws(cx)[i] - before[i];
                    let (mut steps, mut late) = (std::collections::BTreeSet::new(), 0);
                    for (p, d) in delays.iter().enumerate() {
                        let new = changes(&seen[i].iter().map(|s| s[p]).collect::<Vec<_>>());
                        let old = changes(&drawn_every_time(d, windows[i].3, &ticks));
                        // a delay that ends as the screen frame begins falls on either side of it
                        let same = new.len().abs_diff(old.len()) <= 1 && new.iter().zip(&old).all(|(a, b)| a.1 == b.1 && a.0.abs_diff(b.0) <= 1);
                        if !same { bad.push(format!("{name}: (screen frame, picture) {new:?}, not {old:?}")) }
                        late += new.iter().zip(&old).filter(|(a, b)| a.0 != b.0).count();
                        steps.extend(new.iter().map(|c| c.0));
                    }
                    eprintln!("{name}: {} screen frames, {} with a new picture ({late} one off), {n} draws", ticks.len(), steps.len());
                    if n > steps.len() + 2 { bad.push(format!("{name}: {n} draws for {} new pictures", steps.len())) }
                }
                // away from the screen: no draw is asked for; back on it, from the first frame
                for w in &windows { w.0.update(cx, |v, _, cx| { v.shown = false; cx.notify() }).unwrap() }
                tick(cx).await;
                let gone = draws(cx);
                for _ in 0..40 { tick(cx).await; }
                if draws(cx) != gone { bad.push(format!("drawn while no picture is shown: {gone:?}, then {:?}", draws(cx))) }
                for w in &windows { w.0.update(cx, |v, _, cx| { v.shown = true; cx.notify() }).unwrap() }
                tick(cx).await;
                if windows.iter().any(|w| w.2.borrow().iter().any(|f| *f != 0)) { bad.push("back on the screen, not at the first frame".into()) }
                if !bad.is_empty() { eprintln!("{}", bad.join("\n")); std::process::exit(1) }
                eprintln!("frames compared");
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
    }

    #[test]
    fn a_frame_shows_when_it_did_and_nothing_is_drawn_between() {
        let o = crate::screens::size_matrix::child("screens::gif_frames::tests::frames", &crate::tmp::dir("gif-frames")).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        println!("{err}");
        assert!(o.status.success() && err.contains("frames compared"), "{err}");
    }

    /// One 100 ms GIF in a window: `ticks` screen frames, and the pictures they showed.
    async fn play(cx: &mut AsyncApp, screen: &HeadlessScreen, frames: &Rc<RefCell<Vec<usize>>>, ticks: usize) -> Vec<usize> {
        let mut seen = Vec::new();
        for _ in 0..ticks {
            cx.background_executor().timer(Duration::from_micros(16_667)).await;
            screen.refresh(1, false);
            seen.push(frames.borrow()[0]);
        }
        seen
    }

    #[test]
    #[ignore = "run by a_gif_goes_on_at_its_own_speed_after_a_long_stall_and_survives_another_picture, in a process of its own"]
    fn stall_and_swap() {
        gpui::enable_headless_windows();
        Application::headless().run(|cx| {
            cx.spawn(async move |cx| {
                let mut bad = Vec::new();
                let frames = Rc::new(RefCell::new(vec![0]));
                let view = Pictures { all: vec![animation(&[100; 9])], shown: true, draws: 0, frames: frames.clone() };
                let window = cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| view)).unwrap()).unwrap();
                let screen = HeadlessScreen::last().unwrap();
                let before = *play(cx, &screen, &frames, 30).await.last().unwrap();
                std::thread::sleep(Duration::from_millis(2500));
                let began = Instant::now();
                let seen = play(cx, &screen, &frames, 60).await;
                let (new, most) = (changes(&[vec![before], seen].concat()[..]).into_iter().filter(|c| c.0 > 0).collect::<Vec<_>>(), began.elapsed().as_millis() as usize / 100 + 2);
                eprintln!("after 2.5 s: {} new pictures in {} ms", new.len(), began.elapsed().as_millis());
                if new.len() > most || new.len() < 4 { bad.push(format!("after a long stall: {new:?}, at most {most} wanted")) }
                if new.first().map(|c| c.1) != Some((before + 1) % 9) { bad.push(format!("not on from picture {before}: {new:?}")) }
                // the same element gets a picture with fewer frames than the one it is at, then one that stands still
                for (what, delays) in [("two frames", &[100; 2][..]), ("one frame", &[100])] {
                    window.update(cx, |v, _, cx| { v.all = vec![animation(&[100; 9])]; cx.notify() }).unwrap();
                    for _ in 0..200 { if play(cx, &screen, &frames, 1).await[0] >= 3 { break } }
                    window.update(cx, |v, _, cx| { v.all = vec![animation(delays)]; cx.notify() }).unwrap();
                    let seen = play(cx, &screen, &frames, 30).await;
                    eprintln!("{what} instead: {:?}", changes(&seen));
                    if seen[0] != 0 || seen.iter().any(|f| *f >= delays.len()) || (delays.len() > 1) != seen.contains(&1) { bad.push(format!("{what} instead: {seen:?}")) }
                }
                if !bad.is_empty() { eprintln!("{}", bad.join("\n")); std::process::exit(1) }
                eprintln!("stall and swap done");
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
    }

    #[test]
    fn a_gif_goes_on_at_its_own_speed_after_a_long_stall_and_survives_another_picture() {
        let o = crate::screens::size_matrix::child("screens::gif_frames::tests::stall_and_swap", &crate::tmp::dir("gif-stall")).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        println!("{err}");
        assert!(o.status.success() && err.contains("stall and swap done"), "{err}");
    }
}
