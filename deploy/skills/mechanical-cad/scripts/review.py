"""Compare measured CAD quantities or bore/shaft intervals with inclusive bounds."""
import json
import sys
from decimal import Decimal, DecimalException
from pathlib import Path


def number(value):
    if not isinstance(value, Decimal) or not value.is_finite():
        raise ValueError("missing or invalid number")
    return value


def interval(pair):
    if not isinstance(pair, list) or len(pair) != 2:
        raise ValueError("expected two dimension limits")
    low, high = map(number, pair)
    if low < 0 or low > high:
        raise ValueError("invalid dimension interval")
    return low, high


def evaluate(row):
    if not isinstance(row, dict):
        raise ValueError("expected a check object")
    for key in ("item", "unit", "source"):
        if not isinstance(row.get(key), str) or not row[key].strip():
            raise ValueError("missing " + key)
    if set(row) - {"item", "unit", "source", "min", "max", "value", "bore", "shaft"}:
        raise ValueError("unknown check field")
    lower = number(row["min"]) if "min" in row else None
    upper = number(row["max"]) if "max" in row else None
    if lower is None and upper is None:
        raise ValueError("missing bounds")
    if lower is not None and upper is not None and lower > upper:
        raise ValueError("reversed bounds")
    if "bore" in row or "shaft" in row:
        if "value" in row:
            raise ValueError("mixed measurement types")
        a, b = interval(row.get("bore"))
        c, d = interval(row.get("shaft"))
        low, high = a - d, b - c
    else:
        low = high = number(row.get("value"))
    passed = (lower is None or low >= lower) and (upper is None or high <= upper)
    return dict(item=row["item"], source=row["source"], unit=row["unit"],
                measured=[low, high], minimum=lower, maximum=upper,
                status="PASS" if passed else "FAIL")


def main():
    if len(sys.argv) != 2:
        print("Usage: python review.py checks.json", file=sys.stderr)
        return 2
    try:
        rows = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8-sig"),
                          parse_float=Decimal, parse_int=Decimal)
        if not isinstance(rows, list) or not rows:
            raise ValueError("expected a nonempty check list")
    except (ValueError, OSError, DecimalException) as exc:
        print(json.dumps({"status": "UNVERIFIED", "reason": str(exc)}))
        return 2
    results = []
    for index, row in enumerate(rows, 1):
        try:
            results.append(evaluate(row))
        except (ValueError, DecimalException) as exc:
            results.append(dict(row=index, item=row.get("item") if isinstance(row, dict) else None,
                                status="UNVERIFIED", reason=str(exc)))
    print(json.dumps(results, default=str, indent=2))
    states = {r["status"] for r in results}
    return 1 if "FAIL" in states else 2 if "UNVERIFIED" in states else 0


if __name__ == "__main__":
    sys.exit(main())
