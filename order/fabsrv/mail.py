"""Emails at an order's stages: three to the customer, one to us.

    paid     thanks, the moment Stripe confirms the payment
    placed   it is in production: when the order list sets the order placed
    shipped  the tracking number: when the order list has it shipped with a tracking number
    new      to us (FAB_MAIL_NOTIFY): an order was paid and waits to be placed

The order list's two go out only while its "email the customer" box is ticked.
Off until FAB_MAIL_HOST and FAB_MAIL_FROM are set, and in the pilot. A stage's
email is queued in the `mail` table, once per order for good, and sent from a
thread of its own, so neither the return page nor a Save waits on the mail
server; one that fails is tried again by the ten-minute sweep, for a day. Plain
text, to the address Stripe collected: only someone who paid is ever written to.

    python -m fabsrv.mail test someone@example.com                  send every email as a sample
    python -m fabsrv.mail show <order id> paid|placed|shipped|new   print an order's email; nothing is sent
"""
import email.message
import email.utils
import json
import re
import smtplib
import ssl
import sys
import threading
import time
import urllib.parse

from . import config, store

KINDS = ("paid", "placed", "shipped", "new")
# where a courier shows a parcel, by a word of the shipping method the quote named
TRACK = (("dhl", "https://www.dhl.com/en/express/tracking.html?AWB={}"),
         ("ups", "https://www.ups.com/track?tracknum={}"),
         ("fedex", "https://www.fedex.com/fedextrack/?trknbr={}"))
RETRY_FOR = 86400
SMTP = smtplib.SMTP  # tests put a stand-in here
_sending = threading.Lock()
_ADDRESS = re.compile(r"[^@\s<>,;\"]+@[^@\s<>,;\"]+\.[^@\s<>,;\"]+")


def on():
    return bool(config.MAIL_HOST and config.MAIL_FROM) and not config.PILOT


def _line(s, cap):
    """One line that is safe in a header: no control characters, spaces collapsed, capped."""
    s = re.sub(r"\s+", " ", re.sub(r"[\x00-\x1f\x7f]", " ", str(s or ""))).strip()
    return s if len(s) <= cap else s[:cap - 1].rstrip() + "…"


def _first_name(name):
    """The name to greet: the first word of the shipping name when it is a plain word."""
    w = _line(name, 200).split(" ")[0]
    return w if re.fullmatch(r"[^\W\d_]{2,30}", w) else ""


def _domain():
    return email.utils.parseaddr(config.MAIL_FROM)[1].rpartition("@")[2]


def track_url(method, number):
    """The courier's own tracking page for a number, when the method names a courier we know."""
    if not re.fullmatch(r"[A-Za-z0-9-]{6,40}", number):
        return ""
    words = re.findall(r"[a-z]+", method.lower())
    return next((url.format(urllib.parse.quote(number)) for word, url in TRACK if word in words), "")


def text(kind, o, quote):
    """(subject, body) of one stage's email, for an order and its quote."""
    ship = json.loads(o["shipping"] or "{}")
    title = _line(quote.get("title"), 80) or "your parts"
    name = _first_name(ship.get("name"))
    hi = f"Hi {name}," if name else "Hi,"
    how = quote.get("shipping") or {}
    method, days = _line(how.get("method"), 80), _line(how.get("days"), 40)
    if kind == "paid":
        return (f"Thanks for your order: {title}",
                f"{hi}\n\n"
                f"Thanks for your order. We received your payment of ${o['amount'] / 100:,.2f} for \"{title}\" "
                "and are placing it with the manufacturer.\n\n"
                "We'll email you again when it is in production. Backplane also shows the progress in your buy thread.\n\n"
                "Questions? Just reply to this email.\n\n"
                f"{config.COMPANY}\n")
    if kind == "placed":
        ships = (f"Once made, it ships straight to you by {method}" + (f", {days} in transit" if days else "") + "."
                 if method else "Once made, it ships straight to you from the manufacturer.")
        return (f"In production: {title}",
                f"{hi}\n\n"
                f"Your order \"{title}\" is now in production.\n\n"
                f"{ships} We'll email you the tracking number when it leaves.\n\n"
                "Questions? Just reply to this email.\n\n"
                f"Thanks again,\n{config.COMPANY}\n")
    if kind == "shipped":
        number = _line(o["tracking"], 60)
        url = track_url(method, number)
        return (f"Shipped: {title}",
                f"{hi}\n\n"
                f"Your order \"{title}\" has shipped" + (f" by {method}" if method else "")
                + (f", {days} in transit" if method and days else "") + ".\n\n"
                f"Tracking number: {number}\n" + (f"{url}\n" if url else "") + "\n"
                "Questions? Just reply to this email.\n\n"
                f"Thanks again,\n{config.COMPANY}\n")
    if kind == "new":  # to us: what to place and where it goes; the rest is on the order list
        addr = ship.get("address") or {}
        place = ", ".join(_line(addr.get(k), 60) for k in ("city", "state", "country") if addr.get(k))
        paid = f"${o['amount'] / 100:,.2f}"
        return (f"New order: {title} · {paid}",
                "A new order was paid.\n\n"
                f"{title}\n"
                f"{paid}" + (f", shipping to {place}" if place else "") + (f" by {method}" if method else "") + "\n"
                + (f"For {_line(ship.get('name'), 80)}\n" if ship.get("name") else "")
                + f"\nPlace it: {config.PUBLIC_URL}/admin?view=paid\n")
    raise ValueError(f"no email for {kind}")


def to_whom(kind, o):
    """The addresses a stage's email goes to: ours for "new", else the one Stripe collected."""
    return config.MAIL_NOTIFY if kind == "new" else [o["email"]]


def message(kind, o, quote, to=None):
    subject, body = text(kind, o, quote)
    m = email.message.EmailMessage()
    m["From"] = config.MAIL_FROM
    m["To"] = ", ".join(to or to_whom(kind, o))
    m["Subject"] = subject
    reply = config.MAIL_REPLY_TO or config.SUPPORT_EMAIL
    if reply and kind != "new":
        m["Reply-To"] = reply
    m["Date"] = email.utils.formatdate()
    m["Message-ID"] = email.utils.make_msgid(domain=_domain() or None)
    m["Auto-Submitted"] = "auto-generated"  # no out-of-office answers to it
    m.set_content(body, cte="quoted-printable")
    return m


def _send(m, to, copy=True):
    """Hand one message for the addresses `to` to the mail server, over TLS or not at all."""
    if not to or not all(_ADDRESS.fullmatch(a or "") for a in to):
        raise ValueError("no usable address")
    source = (config.MAIL_BIND, 0) if config.MAIL_BIND else None
    with SMTP(config.MAIL_HOST, config.MAIL_PORT, local_hostname=_domain() or None, timeout=20, source_address=source) as s:
        s.starttls(context=ssl.create_default_context())
        if config.MAIL_USER:
            s.login(config.MAIL_USER, config.MAIL_PASSWORD)
        s.send_message(m, to_addrs=[*to, *([config.MAIL_BCC] if copy and config.MAIL_BCC else [])])


def flush():
    """Send what is queued and not sent yet; how many went out."""
    if not on():
        return 0
    n = 0
    with _sending:  # one sender at a time, so nothing goes out twice
        for r in store.unsent_mail(time.time() - RETRY_FOR):
            try:
                o = store.order(r["order_id"])
                quote = json.loads(store.quote(o["quote_id"])["result"] or "{}")
                _send(message(r["kind"], o, quote), to_whom(r["kind"], o), copy=r["kind"] != "new")
            except Exception as e:  # the order list shows why; the log names no address
                store.mail_tried(r["order_id"], r["kind"], error=repr(e)[:300])
                print("mail:", r["order_id"], r["kind"], "not sent:", type(e).__name__, flush=True)
                continue
            store.mail_tried(r["order_id"], r["kind"], sent=time.time())
            n += 1
    return n


def kick():
    threading.Thread(target=flush, daemon=True).start()


def queue(oid, kind):
    """Queue a stage's email for an order and start sending. False when mail is off, or the
    order's email for that stage was queued before."""
    if kind not in KINDS or not on() or (kind == "new" and not config.MAIL_NOTIFY) or not store.queue_mail(oid, kind):
        return False
    kick()
    return True


def _main(argv):
    if len(argv) == 2 and argv[0] == "test":
        if not (config.MAIL_HOST and config.MAIL_FROM):
            return "set FAB_MAIL_HOST and FAB_MAIL_FROM first"
        o = {"email": argv[1], "amount": 5941, "tracking": "1234567890",
             "shipping": json.dumps({"name": "Alex Example", "address": {"city": "Springfield", "state": "IL", "country": "US"}})}
        quote = {"title": "Sample board", "shipping": {"method": "DHL Express (duties paid)", "days": "2-4 business days"}}
        for kind in KINDS:
            m = message(kind, o, quote, to=[argv[1]])
            m.replace_header("Subject", "[test] " + m["Subject"])
            _send(m, [argv[1]], copy=False)
            print("sent:", m["Subject"])
        return 0
    if len(argv) == 3 and argv[0] == "show" and argv[2] in KINDS:
        o = store.order(argv[1])
        if o is None:
            return "no such order"
        m = message(argv[2], o, json.loads(store.quote(o["quote_id"])["result"] or "{}"),
                    to=to_whom(argv[2], o) or ["(FAB_MAIL_NOTIFY is not set)"])
        print(f"From: {m['From']}\nTo: {m['To']}\nSubject: {m['Subject']}\n\n{m.get_content()}", end="")
        return 0
    return __doc__


if __name__ == "__main__":
    sys.exit(_main(sys.argv[1:]))
