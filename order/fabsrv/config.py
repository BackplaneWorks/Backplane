"""Settings, all from the environment (systemd's EnvironmentFile on the server).

Secrets never live in the repository: API keys come from FAB_ENV_FILE or the
process environment, and the fab's pricing pack is installed separately
(FAB_VENDOR, a directory holding a `vendor` package; see vendor_api.py).
"""
import os
import pathlib


def _load_env_file(path):
    """KEY=VALUE lines into os.environ (without overriding what is already set)."""
    try:
        text = pathlib.Path(path).read_text()
    except OSError:
        return
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        os.environ.setdefault(k.strip(), v.strip().strip('"').strip("'"))


_load_env_file(os.environ.get("FAB_ENV_FILE", "/etc/fab/env"))


def env(name, default=""):
    return os.environ.get(name, default)


DATA = pathlib.Path(env("FAB_DATA", "/srv/fab/data"))
VENDOR = env("FAB_VENDOR", "")
# where people reach the server (Buy now links, Stripe's return URLs)
PUBLIC_URL = env("FAB_PUBLIC_URL", "http://127.0.0.1:8090").rstrip("/")

STRIPE_KEY = env("STRIPE_KEY")
# The pilot: checkout runs on a Stripe test key, so no card is charged and
# nothing is ordered; every page says so and points to ordering the exported
# files yourself (FAB_PILOT=1 forces it, 0 turns it off)
PILOT = env("FAB_PILOT", "1" if STRIPE_KEY.startswith("sk_test_") else "0") == "1"
PILOT_NOTE = ("Pilot: ordering through Backplane is still being tested. This checkout is a test and your card will not be "
              "charged. To try it, use the card 4242 4242 4242 4242 with any future date and CVC. To get your parts made now, "
              "order them from any fabricator with the files Backplane exported to the mfg folder of your project.")
# Paying paused (FAB_PAUSED=1): Buy now shows PAUSED_NOTE instead of opening
# Stripe, and checkouts still open are expired; quotes and paid orders carry on
# (FAB_PAUSED_NOTE replaces the text, e.g. to name a fab on this server only)
PAUSED = env("FAB_PAUSED", "0") == "1"
PAUSED_NOTE = env("FAB_PAUSED_NOTE") or ("Thanks for your interest. As of November 8 we have temporarily paused paying through here; we'll be back soon. "
               "You can ask Backplane to export the manufacturing files and order them directly from a PCB manufacturer.")
# who the order terms (/terms) name, and where they send questions; without a
# support email they point to the support details on the Stripe receipt
COMPANY = env("FAB_COMPANY") or "Backplane"
SUPPORT_EMAIL = env("FAB_SUPPORT_EMAIL")
# Emails to the customer at an order's stages (mail.py): off until FAB_MAIL_HOST
# and FAB_MAIL_FROM are set. The server must take STARTTLS on FAB_MAIL_PORT; a
# relay that allows by address needs no FAB_MAIL_USER. FAB_MAIL_BIND is the local
# address to send from (0.0.0.0: over IPv4 only, for a relay that knows only that
# address of ours); FAB_MAIL_BCC gets a copy of every email to a customer, and
# FAB_MAIL_NOTIFY (one address or several, comma-separated) is told of each paid order.
MAIL_HOST = env("FAB_MAIL_HOST")
MAIL_PORT = int(env("FAB_MAIL_PORT", "587"))
MAIL_FROM = env("FAB_MAIL_FROM")          # "Backplane <orders@example.com>"
MAIL_REPLY_TO = env("FAB_MAIL_REPLY_TO")  # default: FAB_SUPPORT_EMAIL, else replies go to the sender
MAIL_USER = env("FAB_MAIL_USER")
MAIL_PASSWORD = env("FAB_MAIL_PASSWORD")
MAIL_BIND = env("FAB_MAIL_BIND")
MAIL_BCC = env("FAB_MAIL_BCC")
MAIL_NOTIFY = [a.strip() for a in env("FAB_MAIL_NOTIFY").split(",") if a.strip()]
MOUSER_KEY = env("MOUSER_API_KEY")
TI_KEY = env("TI_API_KEY")
TI_SECRET = env("TI_API_SECRET")
# the order list at /admin
ADMIN_TOKEN = env("FAB_ADMIN_TOKEN")

FEE = float(env("FAB_FEE", "0.10"))
FEE_CNC = float(env("FAB_FEE_CNC", "0.20"))
QUOTE_DAYS = int(env("FAB_QUOTE_DAYS", "3"))
CURRENCY = "usd"

MAX_UPLOAD = int(env("FAB_MAX_UPLOAD", str(50 * 1024 * 1024)))
MAX_UNPACKED = int(env("FAB_MAX_UNPACKED", str(200 * 1024 * 1024)))
MAX_FILES = int(env("FAB_MAX_FILES", "400"))
# unpaid quotes and their files go after this many days
KEEP_DAYS = int(env("FAB_KEEP_DAYS", "7"))
# analyses running at once (each in its own sandboxed process)
WORKERS = int(env("FAB_WORKERS", "2"))
# behind nginx: trust X-Real-IP from these peers only
TRUSTED_PROXIES = set(env("FAB_TRUSTED_PROXIES", "127.0.0.1,::1").split(","))
VERSION = "1"
