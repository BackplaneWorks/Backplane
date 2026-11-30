"""Stripe Checkout.

A quote's Buy now opens a Checkout Session for the quote's lines; Stripe
collects the card, email, phone and the shipping address (only in the
quote's country, since shipping and duties were priced for it). Payment is
confirmed by asking Stripe for the session, never by trusting the return URL
alone, so no webhook endpoint is needed: the return page and a ten-minute
sweep both ask. A US order keeps the state Stripe collected beside the one
its sales tax was quoted for, for the order list to compare. A payment
confirmed queues the customer's thanks email and our notice of it (mail.py).
"""
import json
import time

import httpx

from . import config, mail, store

API = "https://api.stripe.com/v1"

TERMS_AGREE = ("I agree to the [Backplane order terms]({url}): parts are made to my files by a third-party manufacturer; "
               "if its price comes out higher, I'm asked within 2 business days and can pay the difference or cancel "
               "for a full refund; otherwise an order can't be cancelled or returned once it's placed.")
TERMS = "Parts are made to your files by a third-party manufacturer and ship straight to you."


class Unavailable(Exception):
    pass


def _client():
    if not config.STRIPE_KEY:
        raise Unavailable("payments are not set up yet")
    return httpx.Client(base_url=API, auth=(config.STRIPE_KEY, ""), timeout=20)


def _session(c, sid):
    r = c.get(f"/checkout/sessions/{sid}")
    r.raise_for_status()
    return r.json()


def checkout(row, quote):
    """The URL of an open Checkout for this quote: the one already open, or a new one."""
    qid = row["id"]
    with _client() as c:
        for o in store.q("select * from orders where quote_id = ? and status = 'checkout' order by created desc", qid):
            s = _session(c, o["session"])
            if s.get("status") == "open" and s.get("url"):
                return s["url"]
            _apply(o, s)
        if store.one("select 1 from orders where quote_id = ? and status not in ('checkout','cancelled')", qid):
            return f"{config.PUBLIC_URL}/q/{qid}/done?s=" + store.order_for(qid)["session"]
        data = {
            "mode": "payment",
            "client_reference_id": qid,
            "metadata[quote]": qid,
            "payment_intent_data[description]": f"Backplane order {qid}",
            "payment_intent_data[metadata][quote]": qid,
            "shipping_address_collection[allowed_countries][0]": row["country"],
            "phone_number_collection[enabled]": "true",
            "billing_address_collection": "auto",
            "custom_text[submit][message]": config.PILOT_NOTE if config.PILOT else TERMS,
            # a required box: no payment without agreeing to the order terms; Stripe records the consent
            "consent_collection[terms_of_service]": "required",
            "custom_text[terms_of_service_acceptance][message]": TERMS_AGREE.format(url=f"{config.PUBLIC_URL}/terms"),
            "success_url": f"{config.PUBLIC_URL}/q/{qid}/done?s={{CHECKOUT_SESSION_ID}}",
            "cancel_url": f"{config.PUBLIC_URL}/q/{qid}/cancelled",
            "expires_at": str(int(min(time.time() + 23 * 3600, max(row["expires"], time.time() + 3600)))),
        }
        lines = [ln for ln in quote["lines"] if round(ln["amount"] * 100) > 0]
        for i, ln in enumerate(lines):
            data[f"line_items[{i}][quantity]"] = "1"
            data[f"line_items[{i}][price_data][currency]"] = config.CURRENCY
            data[f"line_items[{i}][price_data][unit_amount]"] = str(round(ln["amount"] * 100))
            data[f"line_items[{i}][price_data][product_data][name]"] = ln["label"]
            if ln.get("detail"):
                data[f"line_items[{i}][price_data][product_data][description]"] = ln["detail"][:300]
        r = c.post("/checkout/sessions", data=data,
                   headers={"Idempotency-Key": f"{qid}-{int(time.time() // 60)}"})
        if r.status_code >= 400:
            print("stripe:", r.status_code, r.text[:500], flush=True)
            raise Unavailable("the payment page could not be opened; try again in a minute")
        s = r.json()
        store.create_order(qid, s["id"], s.get("amount_total") or 0)
        return s["url"]


def shipped_state(row, address):
    """{state, quoted}: the US state Stripe collected and the one the quote's sales tax was worked
    out for ("" when it had none), so the order list can flag a difference; {} outside the US.
    The charge itself is never changed here: the operator refunds or asks for the difference."""
    if (address or {}).get("country") != "US" or row is None:
        return {}
    try:
        quoted = (json.loads(row["result"] or "{}").get("sales_tax") or {}).get("region") or ""
    except ValueError:
        quoted = ""
    return {"state": str(address.get("state") or "").strip().upper(), "quoted": quoted}


def _apply(o, s):
    if s.get("payment_status") == "paid" and o["status"] == "checkout":
        det = s.get("customer_details") or {}
        ship = (s.get("collected_information") or {}).get("shipping_details") or s.get("shipping_details") or {}
        addr = ship.get("address") or {}
        store.change_order(o["id"], "stripe", status="paid", amount=s.get("amount_total") or o["amount"],
                        email=det.get("email") or "", shipping={"name": ship.get("name"), "address": ship.get("address"),
                                                               "phone": det.get("phone"),
                                                               **shipped_state(store.quote(o["quote_id"]), addr)})
        mail.queue(o["id"], "paid")  # the customer's thanks; once, however often Stripe is asked
        mail.queue(o["id"], "new")   # and word to us that an order waits to be placed
    elif s.get("status") == "expired" and o["status"] == "checkout":
        store.change_order(o["id"], "stripe", status="cancelled")


def confirm(o):
    try:
        with _client() as c:
            _apply(o, _session(c, o["session"]))
    except (Unavailable, httpx.HTTPError) as e:
        print("stripe confirm:", repr(e), flush=True)


def expire(o):
    """Close an open Checkout so it can no longer be paid (paying is paused); one
    paid meanwhile is kept as paid."""
    try:
        with _client() as c:
            s = _session(c, o["session"])
            if s.get("status") == "open":
                r = c.post(f"/checkout/sessions/{o['session']}/expire")
                s = r.json() if r.status_code < 400 else _session(c, o["session"])
            _apply(o, s)
    except (Unavailable, httpx.HTTPError) as e:
        print("stripe expire:", repr(e), flush=True)


def reconcile():
    if not config.STRIPE_KEY:
        return
    for o in store.open_checkouts():
        expire(o) if config.PAUSED else confirm(o)
