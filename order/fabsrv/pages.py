"""The few HTML pages: one line on coming back from Stripe (paid or not),
errors, and the order list. A quote is only shown in Backplane; its Buy now
goes straight to Stripe. Everything shown is escaped; no scripts.
"""
import datetime
import html
import json
import urllib.parse

from . import config, duties


CSS = """
:root{--bg:#f7f7f5;--card:#fff;--text:#1c1c1a;--muted:#6b6b66;--line:#e4e4df;--accent:#2f6f4f;--warn:#9a5b00;--bad:#a33}
@media (prefers-color-scheme:dark){:root{--bg:#141413;--card:#1e1e1c;--text:#ecece8;--muted:#9a9a94;--line:#33332f;--accent:#5fbf8f;--warn:#e0a040;--bad:#f07070}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font:15px/1.5 system-ui,-apple-system,Segoe UI,sans-serif}
main{max-width:640px;margin:0 auto;padding:32px 16px 64px}
h1{font-size:22px;margin:0 0 4px}h2{font-size:15px;margin:24px 0 8px;color:var(--muted);font-weight:600}
.sub{color:var(--muted);margin:0 0 20px}
.card{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:16px 18px;margin:12px 0}
table{width:100%;border-collapse:collapse}td{padding:6px 0;vertical-align:top}td.n{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}
tr.total td{border-top:1px solid var(--line);padding-top:10px;font-weight:700;font-size:17px}
.muted{color:var(--muted)}.small{font-size:13px}
button{background:var(--accent);color:#fff;border:0;border-radius:10px;padding:12px 20px;font-size:16px;font-weight:600;cursor:pointer;width:100%}
ol.terms{margin:0;padding-left:22px}ol.terms li{margin:0 0 12px}a{color:var(--accent)}
.bad{color:var(--bad)}.ok{color:var(--accent)}ul{margin:6px 0;padding-left:20px}
.admin td{border-bottom:1px solid var(--line);padding:8px 6px;font-size:13px}.admin input,.admin select{font:inherit}
"""


def e(s):
    return html.escape(str(s if s is not None else ""), quote=True)


def money(x):
    return f"${x:,.2f}"


def page(title, body):
    return (f"<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>"
            f"<meta name=robots content=noindex><title>{e(title)}</title><style>{CSS}</style></head><body><main>{body}</main></body></html>")


def order_status(s):
    return {"paid": "Paid. We're placing your order.", "placed": "Ordered. In production.",
            "shipped": "Shipped.", "delivered": "Delivered.", "refunded": "Refunded.",
            "cancelled": "Cancelled."}.get(s, s)


def done(status):
    if status == "checkout":
        return page("Payment", "<h1>Almost there</h1><p class=sub>Stripe hasn't confirmed the payment yet. "
                               "Reload in a moment; Backplane will show it too.</p>")
    if config.PILOT:
        return page("Payment", "<h1>Thank you</h1><p class=sub>This was a test: ordering through Backplane is a pilot, so your card "
                               "was not charged and nothing is ordered. To get your parts made, order them from any fabricator with "
                               "the files Backplane exported to the mfg folder of your project. You can close this tab.</p>")
    return page("Payment", f"<h1>Thank you</h1><p class=sub>{e(order_status(status))} "
                           "You can close this tab: Backplane shows the progress in your buy thread, and the receipt is in your email.</p>")


def paused():
    return page("Ordering paused", f"<h1>Ordering is paused</h1><p class=sub>{e(config.PAUSED_NOTE)}</p>")


def cancelled():
    return page("Payment", "<h1>Not paid</h1><p class=sub>Nothing was charged. You can close this tab; Buy now in Backplane opens it again.</p>")


# The order terms a buyer agrees to on Stripe's checkout (a required box links
# here). Changing them changes what every later buyer agrees to: bump the date.
TERMS_DATE = "November 17, 2026"  # bump on every change


def terms_items():
    contact = (f'<a href="mailto:{e(config.SUPPORT_EMAIL)}">{e(config.SUPPORT_EMAIL)}</a>' if config.SUPPORT_EMAIL
               else "the support details on your Stripe receipt")
    we = e(config.COMPANY)
    return [
        ("What we do", f"{we} (\"we\") orders your parts from an independent manufacturer as your purchasing agent. "
                       "The manufacturer makes them from your files and ships them straight to you. "
                       "Ownership passes from the manufacturer to you."),
        ("Price", "The price at checkout is the full price: manufacturing, our fee, shipping, and any import duties and "
                  "taxes shown."),
        ("Price changes", "Your parts are made by a third-party manufacturer, which reviews every order after it is "
                          "placed. If its price for your order comes out higher than quoted, we will tell you within 2 "
                          "business days of your payment and ask for the difference. You can pay it, or cancel the "
                          "order for a full refund."),
        ("Your design", "You are responsible for your design and files. Parts are made exactly as submitted. We don't check "
                        "that your design works, is safe, or suits your use. You keep all rights to your design; you let us "
                        "and the manufacturer use your files only to make and ship this order."),
        ("Lawful use", "You confirm the parts are legal to make, export, import and use, and that you, the recipient and the "
                       "destination are not subject to US or UN sanctions. We don't ship to sanctioned countries or regions."),
        ("Custom-made", "Every order is made to your specification, so it can't be cancelled or returned once it has been "
                        "placed with the manufacturer, except as in Price changes. Where the law allows, this also excludes any right to withdraw from "
                        "the purchase."),
        ("Defects", "If what arrives doesn't match your files because of a manufacturing fault, tell us within 30 days of "
                    "delivery, with photos. We will have it remade or refund that part of the order. This is your only "
                    "remedy for defects."),
        ("Delivery", "Delivery dates are estimates. We are not responsible for delays by couriers or customs, or for a wrong "
                     "delivery address you gave."),
        ("Limit of liability", "Our total liability for an order is the amount you paid for it. We are not liable for indirect "
                               "or consequential losses, such as lost profits, lost data or damage to other equipment. "
                               "Nothing here limits rights that the law says can't be limited."),
        ("Law", "These terms are governed by the laws of the State of Delaware, USA."),
        ("Contact", f"Questions or problems: {contact}."),
    ]


def terms():
    items = "".join(f"<li><b>{e(h)}.</b> {t}</li>" for h, t in terms_items())
    return page("Order terms", f"<h1>Order terms</h1><p class=sub>Last updated {e(TERMS_DATE)}. These are the terms of an "
                               f"order placed through Backplane. By paying, you agree to them.</p>"
                               f"<div class=card><ol class=terms>{items}</ol></div>")


def error(code, msg):
    return page("Error", f"<h1>{e(code)}</h1><p class=sub>{e(msg)}</p>")


def _opts(p):
    o = p.get("options") or {}
    return ", ".join(f"{k.replace('_', ' ')} {v}" for k, v in o.items() if v not in (None, False, ""))


def tax_flag(q, ship):
    """A paid US order whose sales tax was quoted for another state than Stripe's address (or for
    none): what the fab will charge instead, so the operator can refund or ask for the difference."""
    t = q.get("sales_tax") or {}
    state = ship.get("state") or ""
    if not t or not state or state == (t.get("region") or ""):
        return ""
    rate = duties.US_SALES_TAX.get(state)
    quoted = f"{t.get('region')} ({t.get('rate'):g}%)" if t.get("region") else f"no state ({t.get('rate'):g}%)"
    if rate is None:
        return f"<p class='small bad'><b>Sales tax</b> quoted for {e(quoted)}, ships to {e(state)}: no rate for it, check it.</p>"
    diff = round(t.get("base", 0) * rate / 100 - t.get("amount", 0), 2)
    what = f"about {money(diff)} more to ask for" if diff > 0 else f"about {money(-diff)} to refund"
    return (f"<p class='small bad'><b>Sales tax</b> quoted for {e(quoted)}, {money(t.get('amount', 0))}; "
            f"ships to {e(state)} ({rate:g}%): {e(what)}.</p>")


# The order list's views: (key, tab label, the kinds of order shown). An order's kind is its status,
# except a checkout nobody paid: "open" while Stripe can still take it, "expired" once it cannot.
VIEWS = (("todo", "To do", ("paid", "placed", "shipped")), ("paid", "Paid: to place", ("paid",)),
         ("placed", "Placed", ("placed",)), ("shipped", "Shipped", ("shipped",)), ("delivered", "Delivered", ("delivered",)),
         ("refunded", "Refunded", ("refunded",)), ("cancelled", "Cancelled after paying", ("cancelled",)),
         ("open", "Open checkouts", ("open",)), ("expired", "Expired checkouts", ("expired",)), ("all", "All", None))
STATUSES = ("paid", "placed", "shipped", "delivered", "refunded", "cancelled")


def kind(o):
    if o["status"] == "checkout":
        return "open"
    return "expired" if o["status"] == "cancelled" and not o["email"] else o["status"]


def _utc(t, fmt="%-d %b %Y %H:%M UTC"):
    return datetime.datetime.fromtimestamp(t, datetime.timezone.utc).strftime(fmt)


def _haystack(o, q, ship):
    addr = ship.get("address") or {}
    return " ".join(str(x or "") for x in (q.get("title"), o["id"], o["quote_id"], o["email"], o["tracking"], o["note"],
                                            ship.get("name"), ship.get("phone"), o["country"], *addr.values())).lower()


def _view_url(view, find):
    return "/admin?" + urllib.parse.urlencode({"view": view, **({"find": find} if find else {})})


# what the order list calls each email (mail.py): three to the customer, "new" to us
MAILS = {"paid": "thanks for your order", "placed": "in production", "shipped": "the tracking number"}
# the emails a Save can still send, by the order's status now
MAIL_NEXT = {"paid": ("placed", "shipped"), "placed": ("shipped",), "shipped": ("shipped",)}


def _mail_lines(sent):
    """An order's emails: when each went out, or why it has not yet."""
    out = []
    for m in sent:
        what = "you “new order”" if m["kind"] == "new" else f"“{e(MAILS.get(m['kind'], m['kind']))}”"
        if m["sent"]:
            out.append(f"<p class='small muted' style='margin:6px 0 0'>Emailed {what} · {e(_utc(m['sent']))}</p>")
        else:
            why = f": {e(m['error'])}" if m["error"] else ""
            out.append(f"<p class='small bad' style='margin:6px 0 0'>Email {what} not sent yet "
                       f"({e(m['tries'])} tries, retried for a day){why}</p>")
    return "".join(out)


def admin(rows, view="todo", find="", logs=None, mails=None, mail_on=False):
    """The orders in one view (VIEWS) matching `find`, each with what to order where: its parts,
    options and costs, the customer's address, the files to download, its history with Undo, and
    the emails it got. While an email is still to come an order has a ticked box: saving it placed
    emails the customer that it is in production, saving it shipped with a tracking number emails
    them the number."""
    logs = logs or {}
    mails = mails or {}
    view = view if any(v[0] == view for v in VIEWS) else "todo"
    words = find.lower().split()
    parsed = []
    for o in rows:
        q = json.loads(o["result"] or "{}")
        ship = json.loads(o["shipping"] or "{}")
        if all(w in _haystack(o, q, ship) for w in words):
            parsed.append((o, q, ship, kind(o)))
    count = {k: sum(1 for p in parsed if ks is None or p[3] in ks) for k, _, ks in VIEWS}
    kinds = {k: ks for k, _, ks in VIEWS}[view]
    back = _view_url(view, find)
    tabs = "".join(f"<a class='{'on' if k == view else ''}' href='{e(_view_url(k, find))}'>{e(label)} <span class=muted>{count[k]}</span></a>"
                   for k, label, _ in VIEWS)
    out = ["<style>main{max-width:1100px}.tabs{display:flex;flex-wrap:wrap;gap:6px;margin:0 0 12px}"
           ".tabs a{border:1px solid var(--line);border-radius:999px;padding:4px 12px;text-decoration:none;color:var(--text);font-size:13px}"
           ".tabs a.on{background:var(--accent);border-color:var(--accent);color:#fff}.tabs a.on .muted{color:#fff}"
           ".find{display:flex;gap:8px;margin:0 0 8px}.find input{flex:1;padding:6px 10px;font:inherit}"
           ".badge{border:1px solid var(--line);border-radius:6px;padding:1px 6px;font-size:12px}"
           ".b-paid{color:var(--warn);border-color:var(--warn)}.b-expired,.b-open{color:var(--muted)}"
           "details{margin-top:8px}summary{cursor:pointer;color:var(--muted);font-size:13px}</style>"
           "<h1>Orders</h1><p class=sub>Place each paid order with the fab using its files and options, then set its status: "
           "the customer's buy thread follows it. " + ("While “email the customer” is ticked, placed emails them that it is "
                                                         "in production, and shipped with a tracking number emails them the number. "
                                                         if mail_on else "") + "Every change is kept under History, with Undo.</p>",
           f"<form class=find method=get action='/admin'><input type=hidden name=view value='{e(view)}'>"
           f"<input name=find value='{e(find)}' placeholder='Find: name, email, project, order or quote id, tracking, note, country, city'>"
           "<button style='width:auto;padding:6px 16px'>Find</button>"
           + (f"<a href='{e(_view_url(view, ''))}' style='align-self:center'>Clear</a>" if find else "") + "</form>",
           f"<nav class=tabs>{tabs}</nav>"]
    shown = [p for p in parsed if kinds is None or p[3] in kinds]
    if not shown:
        out.append("<div class=card>No orders here" + (" match that search." if find else ".") + "</div>")
    for o, q, ship, k in shown:
        man = json.loads(o["manifest"] or "{}") if "manifest" in o.keys() else {}
        addr = ship.get("address") or {}
        a = ", ".join(str(addr.get(x)) for x in ("line1", "line2", "city", "state", "postal_code", "country") if addr.get(x))
        parts = {p["name"]: p for p in man.get("parts", [])}
        rows_html = []
        for p in q.get("parts", []):
            mp = parts.get(p["name"], {})
            rows_html.append(f"<tr><td><b>{e(p['name'])}</b> × {e(p['qty'])}" + (f" ({e(p['assembled'])} assembled)" if p.get("assembled") else "")
                             + f"<br><span class='muted small'>{e(p.get('summary'))}<br>{e(_opts(mp))}</span></td></tr>")
        costs = "".join(f"<tr><td class=small>{e(ln['label'])}</td><td class='n small'>{money(ln['amount'])}</td></tr>" for ln in q.get("part_lines", []))
        costs += "".join(f"<tr><td class=small>{e(ln['label'])}</td><td class='n small'>{money(ln['amount'])}</td></tr>" for ln in q.get("lines", [])[1:])
        unpaid = k in ("open", "expired")
        label = {"open": "open checkout, not paid", "expired": "checkout expired, never paid"}.get(k, o["status"])
        out.append(
            f"<div class=card><table><tr><td><b>{e(q.get('title') or o['quote_id'])}</b> · {money(o['amount'] / 100)} {'not paid' if unpaid else 'paid'}"
            f" · {e(_utc(o['created']))} <span class='badge b-{e(k)}'>{e(label)}</span>"
            f"<br><span class='muted small'>{e(o['id'])} · {e(o['quote_id'])} · updated {e(_utc(o['updated']))}</span></td>"
            f"<td class=n><a href='/admin/files/{e(o['quote_id'])}'>Files (.zip)</a></td></tr></table>"
            f"<table style='margin-top:10px'><tr><td style='width:55%'><table>{''.join(rows_html)}</table></td>"
            f"<td><table>{costs}</table><p class=small><b>Ship to</b> {e(ship.get('name'))}, {e(a)}<br>{e(o['email'])} · {e(ship.get('phone'))}"
            f"<br>{e((q.get('shipping') or {}).get('method'))}</p>{tax_flag(q, ship)}</td></tr></table>")
        if unpaid:  # Stripe alone moves a checkout nobody paid
            out.append("<p class='muted small'>Stripe sets this one's status: it changes here only if the customer pays.</p>")
        else:
            opts = "".join(f"<option{' selected' if s == o['status'] else ''}>{s}</option>" for s in STATUSES)
            got = mails.get(o["id"], [])
            # an email is still to come: this Save sends it unless the box is cleared. An order
            # already shipped starts with it clear: its number is being added later, maybe much later
            due = [k for k in MAIL_NEXT.get(o["status"], ()) if not any(m["kind"] == k for m in got)]
            box = ("<label class=small style='align-self:center;white-space:nowrap' title='"
                   + e("; ".join({"placed": "placed: in production", "shipped": "shipped with a tracking number: the number"}[k] for k in due))
                   + f"'><input type=checkbox name=mail value=1{'' if o['status'] == 'shipped' else ' checked'}> email the customer</label>"
                   if mail_on and o["email"] and due else "")
            out.append(f"<form method=post action='/admin/order/{e(o['id'])}' style='display:flex;gap:8px;margin-top:8px'>"
                       f"<input type=hidden name=back value='{e(back)}'>"
                       f"<select name=status>{opts}</select><input name=tracking placeholder='tracking number' value='{e(o['tracking'])}'>"
                       f"<input name=note placeholder=note value='{e(o['note'])}' style='flex:1'>{box}"
                       "<button style='width:auto;padding:6px 16px'>Save</button></form>" + _mail_lines(got))
        hist = logs.get(o["id"], [])
        if hist:
            items = "".join(f"<li>{e(_utc(h['at']))} · {e('you' if h['by'] == 'admin' else h['by'])}: {e(h['status'])} → {e(h['new_status'])}"
                            + (f" <span class=muted>(tracking was “{e(h['tracking'])}”)</span>" if h["tracking"] else "")
                            + (f" <span class=muted>(note was “{e(h['note'])}”)</span>" if h["note"] else "") + "</li>" for h in hist)
            mine = hist[0]["by"] == "admin"
            undo = (f"<form method=post action='/admin/order/{e(o['id'])}/undo' style='margin:4px 0'>"
                    f"<input type=hidden name=back value='{e(back)}'><button style='width:auto;padding:4px 12px;font-size:13px'>"
                    f"Undo: back to {e(hist[0]['status'])}</button></form>") if mine else ""
            out.append(f"<details{' open' if mine else ''}><summary>History ({len(hist)})</summary>{undo}<ul class=small>{items}</ul></details>")
        out.append("</div>")
    return page("Orders", "".join(out))
