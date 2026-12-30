use super::*;
fn it(n: u64) -> Item { Item { n, c: json!(n) } }
fn out(from: u64, to: u64, xs: &[u64]) -> Out { let mut o = Out::default(); o.add(from, to, xs.iter().map(|n| it(*n)).collect()); o }

#[test] fn far_fail_keeps_items() { let mut o = out(0, 2, &[1, 2]); o.next(); o.done(false, 2); assert_eq!(o.items, vec![it(1), it(2)]); }
#[test] fn far_ack_removes_batch() { let mut o = out(0, 1, &[1]); o.next(); o.done(true, 1); assert!(o.flight.is_empty()); }
#[test] fn far_retry_order() {
    let mut o = out(4, 5, &[5]); o.next(); o.add(5, 6, vec![it(6)]); o.done(false, 5);
    assert_eq!(o.items, vec![it(5), it(6)], "what came meanwhile follows the failed batch, in order");
}
#[test] fn far_release_resends() { let mut o = out(0, 1, &[1]); o.next(); o.done(false, 1); o.release(); assert!(o.due()); }
#[test] fn far_a_batch_follows_what_got_through_only_while_every_push_did() {
    let mut o = Out::default();
    o.add(0, 2, vec![it(1), it(2)]);
    let s = o.next().unwrap(); assert_eq!(s, Send { since: 0, to: 2, items: vec![it(1), it(2)] }, "nothing is known after a start: it follows only its own start");
    assert!(o.next().is_none(), "one at a time");
    o.add(2, 3, vec![it(3)]); assert!(o.next().is_none(), "what comes while one is out waits");
    o.done(true, 2);
    assert_eq!(o.next().unwrap(), Send { since: 2, to: 3, items: vec![it(3)] }, "now it follows the last push through");
    o.add(3, 5, vec![it(4), it(5)]); o.done(false, 3); o.release();
    assert_eq!(o.next().unwrap(), Send { since: 2, to: 5, items: vec![it(3), it(4), it(5)] }, "after a failure it follows only its own start (where the failed batch began)");
}

#[test] fn far_a_link_that_takes_nothing_holds_a_bounded_queue_and_is_told_the_gap() {
    let mut o = Out::default();
    for n in 1..=(MAX_WAITING as u64 + 1) { o.add(n - 1, n, vec![it(n)]); }
    assert!(o.items.is_empty() && o.lost, "past the limit the items are dropped");
    let s = o.next().unwrap();
    let last = MAX_WAITING as u64 + 1;
    assert_eq!(s, Send { since: last, to: last, items: vec![] }, "the gap form: only where the log ends");
    o.done(false, last); assert!(o.lost && o.items.is_empty(), "a failed gap is owed again, not forgotten"); o.release();
    o.add(last, last + 1, vec![it(last + 1)]);
    let s = o.next().unwrap(); assert_eq!(s.items.len(), 1, "what comes after the loss is sent; the gap before it is why the other end pulls");
    o.done(true, last + 1); assert!(!o.lost && !o.flight_lost);
    // a failing flight plus what waited cannot grow past the limit either
    let mut o = Out::default();
    o.add(0, 5000, (1..=5000).map(it).collect()); o.next().unwrap(); o.add(5000, 10_000, (5001..=10_000).map(it).collect());
    o.done(false, 5000); o.release(); assert_eq!(o.items.len(), 10_000);
    o.add(10_000, 10_001, vec![it(10_001)]); assert!(o.lost && o.items.is_empty());
}

#[test]
fn overflow_while_sending_still_tells_the_mirror_to_pull() {
    for ok in [true, false] {
        for tail in [false, true] {
            let mut o = out(0, 1, &[1]);
            let first = o.next().unwrap();
            let end = MAX_WAITING as u64 + 2;
            o.add(1, end, (2..=end).map(it).collect());
            if tail { o.add(end, end + 1, vec![it(end + 1)]) }
            o.done(ok, first.to);
            o.release();
            let next = o.next().unwrap();
            let mirror = crate::net::far::take(if ok { 1 } else { 0 }, next.since, next.to, &next.items);
            assert!(mirror.gap, "ok={ok} tail={tail}");
        }
    }
}
