"""An order's emails (fabsrv/mail.py) against a stand-in mail server: what each says and to whom,
what queues it, that an order gets each once, that a refused one is tried again, and that nothing
goes out while mail is off."""
import secrets
import smtplib
import time

import pytest
from fastapi.testclient import TestClient

from fabsrv import app as appmod, config, mail, pay, store


class Server:
    """A stand-in mail server: keeps what it is handed, or refuses it."""
    sent, fail, seen = [], None, {}

    def __init__(self, host, port, **kw):
        Server.seen = {"host": host, "port": port, **kw}
        self.tls = False

    def __enter__(self):
        return self

    def __exit__(self, *a):
        return False

    def starttls(self, context=None):
        self.tls = True

    def login(self, user, password):
        Server.seen["login"] = (user, password)

    def send_message(self, m, to_addrs=None):
        assert self.tls, "handed over in the clear"
        if Server.fail:
            raise Server.fail
        Server.sent.append((m, list(to_addrs)))


INSTALL = "mail-install-0123456789"


@pytest.fixture
def post(monkeypatch):
    Server.sent, Server.fail, Server.seen = [], None, {}
    monkeypatch.setattr(mail, "SMTP", Server)
    monkeypatch.setattr(mail, "kick", mail.flush)  # send in the caller, so a test sees it at once
    monkeypatch.setattr(config, "MAIL_HOST", "relay.example.com")
    monkeypatch.setattr(config, "MAIL_FROM", "Backplane <orders@example.com>")
    monkeypatch.setattr(config, "PILOT", False)
    yield Server
    # the other suites count the orders in the one test database: leave none of ours behind
    mine = "(select o.id from orders o join quotes q on q.id = o.quote_id where q.install = ?)"
    store.q(f"delete from mail where order_id in {mine}", INSTALL)
    store.q(f"delete from order_log where order_id in {mine}", INSTALL)
    store.q("delete from orders where quote_id in (select id from quotes where install = ?)", INSTALL)
    store.q("delete from quotes where install = ?", INSTALL)


def order(title="Amp board", status="checkout", email="ada@example.com", name="Ada Lovelace",
          method="DHL Express (duties paid)"):
    qid, _ = store.create_quote(INSTALL, "127.0.0.1", "US", {"title": title})
    store.set_quote(qid, status="ready", result={"title": title, "parts": [], "lines": [],
                                                 "shipping": {"method": method, "days": "2-4 business days"}})
    oid = store.create_order(qid, "cs_test_" + secrets.token_hex(6), 5941)
    if status != "checkout":
        store.set_order(oid, status=status, email=email, shipping={"name": name, "address": {"country": "US"}})
    return oid


PAID = {"payment_status": "paid", "amount_total": 5941, "customer_details": {"email": "ada@example.com", "phone": "1"},
        "shipping_details": {"name": "Ada Lovelace", "address": {"country": "US", "state": "GA"}}}


def admin():
    c = TestClient(appmod.app)
    c.cookies.set("fab_admin", config.ADMIN_TOKEN)
    return c


def save(c, oid, **data):
    r = c.post(f"/admin/order/{oid}", data=data, follow_redirects=False)
    assert r.status_code == 303, r.text
    return r


def test_a_confirmed_payment_sends_the_thanks_once(post):
    oid = order()
    stale = store.order(oid)  # the return page and the sweep can both hold the order as it was
    pay._apply(stale, PAID)
    pay._apply(stale, PAID)
    assert len(post.sent) == 1, "one thanks, however often Stripe is asked"
    m, to = post.sent[0]
    assert to == ["ada@example.com"] and m["To"] == "ada@example.com" and m["From"] == "Backplane <orders@example.com>"
    assert m["Subject"] == "Thanks for your order: Amp board" and m["Reply-To"] is None
    body = m.get_content()
    assert body.startswith("Hi Ada,\n") and "payment of $59.41" in body and '"Amp board"' in body
    assert m.get_content_type() == "text/plain" and m["Message-ID"].endswith("@example.com>")
    assert post.seen["host"] == "relay.example.com" and post.seen["port"] == 587
    assert post.seen["local_hostname"] == "example.com" and post.seen["source_address"] is None and "login" not in post.seen
    row = store.mails()[oid][0]
    assert (row["kind"], row["tries"], row["error"]) == ("paid", 1, "") and row["sent"]
    # a checkout that expired unpaid says nothing
    gone = order()
    pay._apply(store.order(gone), {"status": "expired"})
    assert store.order(gone)["status"] == "cancelled" and len(post.sent) == 1


def test_a_paid_order_is_told_to_us_too(post, monkeypatch):
    monkeypatch.setattr(config, "MAIL_NOTIFY", ["sam@example.com", "alex@example.com"])
    monkeypatch.setattr(config, "MAIL_BCC", "copy@example.com")
    monkeypatch.setattr(config, "SUPPORT_EMAIL", "help@example.com")
    oid = order()
    pay._apply(store.order(oid), PAID)
    pay._apply(store.order(oid), PAID)
    assert [m["Subject"] for m, _ in post.sent] == ["Thanks for your order: Amp board", "New order: Amp board · $59.41"]
    m, to = post.sent[1]
    assert to == ["sam@example.com", "alex@example.com"], "to us alone: no customer, no copy"
    assert m["To"] == "sam@example.com, alex@example.com" and m["Reply-To"] is None
    assert m.get_content() == ("A new order was paid.\n\nAmp board\n$59.41, shipping to GA, US by DHL Express (duties paid)\n"
                               "For Ada Lovelace\n\nPlace it: http://testserver/admin?view=paid\n")
    page = admin().get("/admin", params={"view": "all", "find": oid}).text
    assert "Emailed “thanks for your order”" in page and "Emailed you “new order”" in page


def test_the_order_list_emails_production_then_the_tracking_number(post):
    c, oid = admin(), order(status="paid")
    page = lambda: c.get("/admin", params={"view": "all", "find": oid}).text  # noqa: E731
    assert "name=mail value=1 checked> email the customer" in page() and "placed emails them" in page()

    save(c, oid, status="placed")  # a Save that is not the page's own (no box): nobody is emailed
    assert post.sent == []
    assert c.post(f"/admin/order/{oid}/undo", follow_redirects=False).status_code == 303
    save(c, oid, status="placed", mail="1")
    m, to = post.sent[0]
    assert len(post.sent) == 1 and to == ["ada@example.com"] and m["Subject"] == "In production: Amp board"
    body = m.get_content()
    assert "Hi Ada," in body and "is now in production" in body
    assert "ships straight to you by DHL Express (duties paid), 2-4 business days in transit." in body
    assert "email you the tracking number" in body
    # set again after an Undo: still one
    assert c.post(f"/admin/order/{oid}/undo", follow_redirects=False).status_code == 303
    save(c, oid, status="placed", mail="1")
    assert len(post.sent) == 1
    assert "Emailed “in production”" in page() and "name=mail value=1 checked>" in page(), "the tracking email is still to come"

    save(c, oid, status="shipped", mail="1")  # shipped, but no number yet: nothing to tell
    assert len(post.sent) == 1
    assert "name=mail value=1> email the customer" in page(), "an order already shipped starts with the box clear"
    save(c, oid, status="shipped", tracking=" 1234567890 ", mail="1")  # the number, added later
    m, to = post.sent[1]
    assert len(post.sent) == 2 and to == ["ada@example.com"] and m["Subject"] == "Shipped: Amp board"
    body = m.get_content()
    assert "has shipped by DHL Express (duties paid), 2-4 business days in transit." in body
    assert "Tracking number: 1234567890\nhttps://www.dhl.com/en/express/tracking.html?AWB=1234567890\n" in body
    save(c, oid, status="shipped", tracking="1234567899", mail="1")  # a corrected number is not sent again
    assert len(post.sent) == 2
    assert "Emailed “the tracking number”" in page() and "name=mail" not in page(), "nothing left to send"

    # straight from paid to shipped: the tracking number alone
    direct = order(title="Pedal board", status="paid", method="Global Standard Direct Line")
    save(c, direct, status="shipped", tracking="LX123456789CN", mail="1")
    m, _ = post.sent[2]
    assert len(post.sent) == 3 and m["Subject"] == "Shipped: Pedal board"
    assert "Tracking number: LX123456789CN\n\n" in m.get_content(), "no link for a courier we don't know"


def test_a_refused_email_is_kept_and_tried_again(post, capsys):
    c, oid = admin(), order(status="paid")
    post.fail = smtplib.SMTPRecipientsRefused({"ada@example.com": (550, b"relay not allowed")})
    save(c, oid, status="placed", mail="1")
    row = store.mails()[oid][0]
    assert post.sent == [] and row["sent"] is None and row["tries"] == 1 and "550" in row["error"]
    assert store.order(oid)["status"] == "placed", "the Save itself never waits on, or fails with, the mail server"
    out = capsys.readouterr().out
    assert "not sent: SMTPRecipientsRefused" in out and "ada@example.com" not in out, "the log names no address"
    assert "Email “in production” not sent yet (1 tries, retried for a day)" in c.get("/admin", params={"view": "all", "find": oid}).text
    post.fail = None
    assert mail.flush() == 1 and len(post.sent) == 1 and store.mails()[oid][0]["sent"]
    assert mail.flush() == 0 and len(post.sent) == 1
    # one nobody took for a day is given up on
    old = order(status="paid")
    store.queue_mail(old, "placed")
    store.q("update mail set queued = ? where order_id = ?", time.time() - mail.RETRY_FOR - 60, old)
    assert mail.flush() == 0 and len(post.sent) == 1
    # an order with no usable address is never handed to the server
    blank = order(status="paid", email="")
    assert mail.queue(blank, "placed") and store.mails()[blank][0]["sent"] is None and len(post.sent) == 1


def test_nothing_is_sent_while_mail_is_off_or_in_the_pilot(post, monkeypatch):
    c = admin()
    for name, value in (("MAIL_HOST", ""), ("MAIL_FROM", ""), ("PILOT", True)):
        with monkeypatch.context() as m:
            m.setattr(config, name, value)
            oid = order()
            pay._apply(store.order(oid), PAID)
            assert store.order(oid)["status"] == "paid"
            save(c, oid, status="placed", mail="1")
            page = c.get("/admin", params={"view": "all", "find": oid}).text
            assert "name=mail" not in page and "emails them" not in page
            assert mail.flush() == 0
    assert post.sent == [] and store.mails() == {}, "nothing is kept to go out later either"


def test_emails_are_one_safe_message_each(post, monkeypatch):
    monkeypatch.setattr(config, "SUPPORT_EMAIL", "help@example.com")
    monkeypatch.setattr(config, "MAIL_BCC", "copy@example.com")
    monkeypatch.setattr(config, "MAIL_BIND", "0.0.0.0")
    monkeypatch.setattr(config, "MAIL_USER", "sender")
    monkeypatch.setattr(config, "MAIL_PASSWORD", "secret")
    oid = order(title="Evil\r\nBcc: thief@example.com " + "x" * 200, status="paid", name="4 Chains Ltd")
    assert mail.queue(oid, "placed") and not mail.queue(oid, "placed") and not mail.queue(oid, "refunded")
    m, to = post.sent[0]
    assert to == ["ada@example.com", "copy@example.com"] and m["Bcc"] is None, "the copy is not named in the message"
    assert "\n" not in m["Subject"] and "\r" not in m["Subject"] and len(m["Subject"]) < 100 and m["Subject"].endswith("…")
    assert m["Reply-To"] == "help@example.com" and m["Auto-Submitted"] == "auto-generated"
    assert m.get_content().startswith("Hi,\n"), "a name that is not a plain word is not used to greet"
    assert post.seen["source_address"] == ("0.0.0.0", 0) and post.seen["login"] == ("sender", "secret")
    # the courier's page only for a courier and a number we know the shape of
    assert mail.track_url("UPS Express Saver (duties paid)", "1Z999AA10123456784") == "https://www.ups.com/track?tracknum=1Z999AA10123456784"
    assert mail.track_url("FedEx International Priority", "123456789012").startswith("https://www.fedex.com/")
    assert mail.track_url("Groups Express", "1234567890") == "" and mail.track_url("DHL Express", "12 34&x=1") == ""


def test_the_command_line_shows_and_tests(post, capsys):
    oid = order(status="paid")
    assert mail._main(["show", oid, "paid"]) == 0
    out = capsys.readouterr().out
    assert "To: ada@example.com" in out and "Subject: Thanks for your order: Amp board" in out and "Hi Ada," in out
    assert post.sent == [], "show sends nothing"
    assert mail._main(["test", "me@example.com"]) == 0
    assert [(m["Subject"], m["To"], to) for m, to in post.sent] == [
        ("[test] Thanks for your order: Sample board", "me@example.com", ["me@example.com"]),
        ("[test] In production: Sample board", "me@example.com", ["me@example.com"]),
        ("[test] Shipped: Sample board", "me@example.com", ["me@example.com"]),
        ("[test] New order: Sample board · $59.41", "me@example.com", ["me@example.com"])]
    assert mail._main(["show", "o_nobody", "paid"]) == "no such order" and "python -m fabsrv.mail" in mail._main([])
