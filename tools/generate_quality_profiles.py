"""Generate FX-21A/B high/standard/low RON profiles from the sample-library bases.

All profile fields are ordinary emitter/renderer parameters, so the generated
assets can be loaded by both the editor and the engine without code changes.
The high profile is a byte-identical copy of the base asset apart from the
top-level name comment; standard/low scale emission, capacity and trail cost.
"""
from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(r"E:\re\assets\quality\stage3")
OUT = Path(r"E:\re\assets\quality\stage3\quality")

PROFILES = {
    "standard": {
        "rate": 0.70,
        "capacity": 0.75,
        "trail_samples": 0.70,
        "interval": 1.20,
        "size": 0.90,
        "disable_expensive": False,
    },
    "low": {
        "rate": 0.40,
        "capacity": 0.45,
        "trail_samples": 0.35,
        "interval": 1.60,
        "size": 0.80,
        "disable_expensive": True,
    },
}


def scale_number(match: re.Match[str], factor: float, digits: int = 4) -> str:
    value = float(match.group(2)) * factor
    if digits == 0:
        # Integer fields (capacity / trail_max_samples / resolution) must NOT
        # rstrip zeros: 300 -> "300", not "3". This truncation used to produce
        # standard-tier capacities smaller than low tier.
        text = str(int(round(value)))
    else:
        text = f"{value:.{digits}f}".rstrip("0").rstrip(".")
    return f"{match.group(1)}{text}"


def transform(source: str, tier: str, label: str) -> str:
    cfg = PROFILES[tier]
    text = source
    text = re.sub(r'("rate": )([0-9.]+)', lambda m: scale_number(m, cfg["rate"]), text)
    text = re.sub(
        r"(capacity: )([0-9]+)",
        lambda m: scale_number(m, cfg["capacity"], digits=0),
        text,
    )
    text = re.sub(
        r"(trail_max_samples: )([0-9]+)",
        lambda m: scale_number(m, cfg["trail_samples"], digits=0),
        text,
    )
    text = re.sub(
        r"(trail_sample_interval: )([0-9.]+)",
        lambda m: scale_number(m, cfg["interval"]),
        text,
    )
    text = re.sub(r"(initial_size: )([0-9.]+)", lambda m: scale_number(m, cfg["size"]), text)
    if cfg["disable_expensive"]:
        text = re.sub(
            r'(\(id: "(?:velocity_field|curl_noise)", )enabled: true',
            r"\1enabled: false",
            text,
        )
        text = re.sub(
            r'("resolution": )([0-9.]+)',
            lambda m: scale_number(m, 0.5, digits=0),
            text,
        )
    text = text.replace('name: "FX21A Energy Filaments"', f'name: "{label}"')
    text = text.replace('name: "FX21B Cyan Flow Band"', f'name: "{label}"')
    header = (
        f"// {label} — FX-21 档位资产（由 tools/generate_quality_profiles.py 生成）。\n"
        f"// tier={tier}：rate x{cfg['rate']}, capacity x{cfg['capacity']}, "
        f"trail_samples x{cfg['trail_samples']}, interval x{cfg['interval']}, "
        f"size x{cfg['size']}, expensive_modules_off={cfg['disable_expensive']}。\n"
    )
    return header + text


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    jobs = [
        ("fx21a_energy_filaments.ron", "FX21A", "FX21A Energy Filaments"),
        ("fx21b_flow_band.ron", "FX21B", "FX21B Cyan Flow Band"),
    ]
    for filename, prefix, base_label in jobs:
        source = (ROOT / filename).read_text(encoding="utf-8")
        (OUT / f"{prefix.lower()}_high.ron").write_text(
            f"// {prefix} HIGH — 基准资产原样（仅改顶层 name）。\n"
            + source.replace(f'name: "{base_label}"', f'name: "{prefix} HIGH"'),
            encoding="utf-8",
            newline="\n",
        )
        for tier, label in [
            ("standard", f"{prefix} STANDARD"),
            ("low", f"{prefix} LOW"),
        ]:
            (OUT / f"{prefix.lower()}_{tier}.ron").write_text(
                transform(source, tier, label), encoding="utf-8", newline="\n"
            )


if __name__ == "__main__":
    main()
