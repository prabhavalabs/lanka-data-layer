#!/usr/bin/env python3
"""Writes registry/crosswalks/budget-head-sector.csv from the printed heads of the Budget Estimates.

Input (stdin): one `edition<TAB>head<TAB>printed row label` line per head row of each book, for example

    psql -At -F$'\t' -c "SELECT DISTINCT p.locator->>'edition', substring(ds.dims from 'head=([0-9]+)'),
      p.locator->>'row' FROM data.observations o JOIN catalog.dim_sets ds ON ds.key = o.dims_key
      JOIN data.obs_provenance p ON p.obs_id = o.obs_id AND p.dataset_key = o.dataset_key
      JOIN catalog.datasets d ON d.key = o.dataset_key
      WHERE d.id = 'budget-estimates-heads' AND o.vto = 2147483647 AND ds.dims !~ 'head=total'"

A head is classified by the first of: a head override (the head number and a word of the printed
name), then the keyword rules in order. A head that matches neither stops the script: it is never
guessed. The CSV is the reviewed artefact; the recipe reads it, not this script.
"""

import csv
import re
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parents[2] / "crosswalks" / "budget-head-sector.csv"

GPS = "general_public_services"
FIN = "public_debt_and_finance"
AGR = "agriculture"
IND = "industry_trade_tourism"
ECO = "other_economic_affairs"
CUL = "recreation_culture_religion"
HOU = "housing_community"
SOC = "social_protection"
ORD = "public_order"

# (head, lower-case fragment of the printed name, sector, reason). Judgment calls: mixed mandates, and
# names a keyword would send to the wrong function.
OVERRIDES = [
    ("004", "judges", ORD, "judiciary (law courts)"),
    ("007", "judicial", ORD, "judiciary (law courts)"),
    ("008", "police commission", ORD, "police oversight"),
    ("009", "appeals tribunal", ORD, "tribunal (law courts)"),
    ("010", "bribery", ORD, "anti-corruption investigation and prosecution"),
    ("013", "human rights", ORD, "judgment: rights protection, placed with justice"),
    ("135", "human rights", ORD, "judgment: the 2027 draft row is read as head 135; the name is the Human Rights Commission (head 13)"),
    ("012", "education commission", "education", "education policy commission"),
    ("101", "wayamba", CUL, "judgment: Buddhasasana with a regional portfolio; religion is dominant"),
    ("104", "economic", GPS, "judgment: economic planning and policy coordination; the 2019 ministry also held resettlement, northern development and youth"),
    ("105", "mass media", CUL, "broadcasting and publishing (COFOG 08.3)"),
    ("106", "disaster", ORD, "judgment: civil protection"),
    ("108", "postal", ECO, "judgment: postal services are the larger part; also Muslim religious affairs"),
    ("111", "health", "health", "health; the head also holds mass media from the 2025 book"),
    ("112", "foreign", GPS, "external affairs; foreign employment and tourism are small parts"),
    ("116", "trade", IND, "trade and commerce; food security and co-operatives are small parts"),
    ("117", "higher education and highways", "transport", "judgment: highway capital is larger than the university grants under the same head"),
    ("118", "agriculture", AGR, "agriculture; 2019 and later combine irrigation, livestock, lands or fisheries"),
    ("122", "tourism and lands", IND, "judgment: tourism with lands"),
    ("122", "mass media", CUL, "judgment: parliamentary reforms with mass media; the media vote is the larger"),
    ("122", "parliamentary reforms", AGR, "judgment: lands (land settlement, COFOG 04.2) with parliamentary reforms"),
    ("122", "lands", AGR, "judgment: land administration and settlement (COFOG 04.2)"),
    ("123", "housing", HOU, "housing and urban development; water supply or cultural affairs in some books"),
    ("124", "primary industries and social", SOC, "judgment: social empowerment (Samurdhi) is larger than primary industries"),
    ("124", "rural development, social security", SOC, "judgment: social security is the dominant transfer; also rural development"),
    ("124", "social empowerment", SOC, "social welfare"),
    ("126", "education", "education", "education"),
    ("130", "public", GPS, "judgment: central administration. Includes the pensions vote; holds provincial council grants in the 2023 book"),
    ("135", "plantation", AGR, "judgment: plantation industry; also estate community infrastructure"),
    ("140", "hill country", HOU, "estate community infrastructure and housing"),
    ("145", "prisons", ORD, "judgment: prisons are dominant; also resettlement and Hindu religious affairs"),
    ("147", "regional development", HOU, "judgment: community development (COFOG 06.2)"),
    ("148", "development assignment", GPS, "general development coordination"),
    ("153", "lands", AGR, "judgment: land administration and settlement (COFOG 04.2)"),
    ("155", "provincial councils", "provincial_councils", "judgment: the head is mostly the block grants to provincial councils; also local government (and home affairs in 2019)"),
    ("157", "national", GPS, "national integration and official languages"),
    ("158", "public enterprise", ECO, "state enterprise development; Kandyan heritage in 2019"),
    ("159", "tourism", IND, "tourism is dominant; also wildlife or Christian religious affairs"),
    ("160", "mahaweli", AGR, "judgment: Mahaweli irrigation is the larger part; also environment"),
    ("161", "wildlife", "environment", "biodiversity and forest protection"),
    ("163", "internal affairs", GPS, "judgment: internal administration; also Wayamba development and cultural affairs"),
    ("166", "water supply", HOU, "judgment: water supply and urban development (COFOG 06.3); higher education in 2019 under the same head"),
    ("176", "ports", "transport", "ports, shipping and aviation"),
    ("192", "law", ORD, "police"),
    ("193", "labour", ECO, "labour affairs (COFOG 04.1); foreign employment or regional development in some books"),
    ("194", "telecommunication", ECO, "judgment: digital infrastructure is dominant; also sports or foreign employment"),
    ("194", "youth", CUL, "sports and youth"),
    ("194", "sports", CUL, "sports and youth"),
    ("409", "internal security", ORD, "judgment: internal security (the police are under this portfolio in the 2020 book); also home affairs and disaster management"),
    ("409", "state security", GPS, "judgment: home affairs (district administration); the police moved to Public Security in this book"),
    ("409", "home affairs", GPS, "district administration"),
    ("403", "school", "education", "judgment: pre-schools, primary education and school infrastructure with women and child development"),
    ("413", "money and capital", FIN, "finance function (state ministry under Finance)"),
    ("416", "indigenous medicine", "health", "health"),
    ("419", "regional co", GPS, "regional co-operation"),
    ("421", "skills development", "education", "vocational education"),
    ("430", "land management", AGR, "judgment: land administration and settlement (COFOG 04.2)"),
    ("437", "aviation", "transport", "judgment: aviation with export zones"),
    ("442", "national security", "defence", "judgment: national security with disaster management"),
    ("411", "urban development", HOU, "judgment: urban development is dominant; also waste disposal and, to 2021, coast conservation"),
    ("415", "rural housing", HOU, "judgment: rural housing; also building material industries"),
    ("420", "provincial councils", "provincial_councils", "judgment: state ministry that carries the block grants to provincial councils"),
    ("999", "discontinued", "unclassified", "the books print the closed heads as one line without their names"),
    ("334", "multipurpose development", GPS, "judgment: multipurpose task force (graduate placement) under central administration"),
    ("053", "economic reforms", ECO, "economic reform; also public distribution"),
]

# Heads 1-49 (special spending units) of the executive, the legislature, fiscal and oversight bodies.
SPENDING_UNITS = (
    r"(president|prime minister|cabinet|public service commission|parliament|election|audit|finance commission"
    r"|parliamentary commissioner|procurement|delimitation|right to information)"
)

# (regex on the lower-case printed name, sector, reason). The first match wins; "non cabinet" is ignored.
RULES = [
    (r"provincial council$", "provincial_councils", "a provincial council head"),
    (r"^ministry of finance", FIN, "Ministry of Finance: interest and central transfers (principal repayments are split off by expenditure type)"),
    (r"\bdefence\b", "defence", "defence"),
    (r"(public security|justice|prison|community police)", ORD, "police, courts or prisons"),
    (r"(health|pharmaceutical|medicine|covid)", "health", "health"),
    (r"(education|pirivena|skills development)", "education", "education"),
    (r"(samurdhi|social empowerment|\bwomen\b)", SOC, "social welfare, women and children"),
    (r"(buddha|religious|cultural|heritage|performing arts|mass media|\bsports\b)", CUL, "culture, religion, media or sport"),
    (r"(transport|highways|\broads\b|aviation|shipping|\bports?\b|\bbus\b|\btrain\b)", "transport", "transport"),
    (r"(agriculture|irrigation|fisheries|\bfish\b|plantation|livestock|paddy|\bcrops?\b|fertilizer|coconut|tea and rubber|mahaweli|\btanks\b|rural economic|primary industries)", AGR, "agriculture, fisheries or irrigation"),
    (r"(\bpower\b|energy|petroleum)", "energy", "fuel and energy"),
    (r"(industr|\btrade\b(?! union)|commerce|tourism|investment|co-?operative|consumer|batik|\bgem\b)", IND, "industry, trade or tourism"),
    (r"(labour|foreign employment|technology|digital|telecommunication|science|public enterprise|postal)", ECO, "labour, communications, science or state enterprise"),
    (r"(environment|wildlife|forest|coast conservation)", "environment", "environmental protection"),
    (r"(housing|urban|water supply|megapolis|city planning|estate infrastructure|community infrastructure|special areas|drinking water)", HOU, "housing, urban development or water supply"),
    (r"(home affairs|public administration|foreign|integration|reconciliation|special assignments|co-?ordination|management audit|economic policies|national policies)", GPS, "central administration, external affairs or coordination"),
]


def clean(label: str) -> str:
    """The printed name without its head number, page numerals and print noise."""
    s = label.replace("­", "")
    s = re.sub(r"^\s*(?:[IVXL]+\s+)?[0O]*\d{1,4}[^A-Za-z]*", "", s)
    s = re.sub(r"\s+[IVXL]{2,}$", "", s)
    s = re.sub(r"(\w)- +(?=[a-z])", r"\1-", s)
    return re.sub(r"\s+", " ", s).strip()


def key(name: str) -> str:
    """What the recipe matches on (the same rule as `label_key` in lanka-enrich)."""
    return re.sub(r"[^a-z0-9]", "", clean(name).lower())


def classify(head: str, name: str) -> tuple[str, str] | None:
    low = name.lower()
    for code, fragment, sector, reason in OVERRIDES:
        if code == head and fragment in low:
            return sector, reason
    if int(head) < 50 and re.search(SPENDING_UNITS, low):
        return GPS, "keyword rule: executive, legislature, fiscal or oversight body"
    for pattern, sector, reason in RULES:
        if re.search(pattern, low.replace("non cabinet", "")):
            return sector, f"keyword rule: {reason}"
    return None


def main() -> None:
    seen: dict[tuple[str, str], dict[str, str]] = {}
    for line in sys.stdin:
        if not line.strip():
            continue
        edition, head, label = line.rstrip("\n").split("\t")
        seen.setdefault((head, key(label)), {})[edition] = clean(label)
    rows, unmatched = [], []
    for (head, _), books in sorted(seen.items(), key=lambda i: (i[0][0], min(i[1]))):
        # The longest spelling of the latest book reads best (OCR drops characters, not adds them).
        name = books[max(books)]
        found = classify(head, name)
        if found is None:
            unmatched.append(f"{head} {name} ({' '.join(sorted(books))})")
            continue
        rows.append((head, name, " ".join(sorted(books)), *found))
    if unmatched:
        sys.exit("no rule or override for:\n  " + "\n  ".join(unmatched))
    with OUT.open("w", newline="", encoding="utf-8") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(("code", "label", "editions", "group", "reason"))
        w.writerows(rows)
    judged = sum(1 for r in rows if r[4].startswith("judgment"))
    pairs = sum(len(r[2].split()) for r in rows)
    print(f"{len(rows)} (head, name) rows, {pairs} (book, head, name) pairs, {judged} judgment rows", file=sys.stderr)


if __name__ == "__main__":
    main()
