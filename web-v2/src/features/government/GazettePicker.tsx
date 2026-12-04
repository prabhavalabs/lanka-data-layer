// One side of the "What changed" pickers: a searchable list of the gazettes that can be compared, grouped by president,
// plus a free date. Typing "2412", "2412/08", "nov 2024", "2024-11-25", "sirisena" or "full list" finds the right rows.
import { useQuery } from "@tanstack/react-query";
import { useCallback, useId, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { instrumentsQuery, type Instrument } from "@/api/civic";
import { Badge } from "@/components/ui/badge";
import {
  Combobox,
  normalize,
  type ComboGroup,
  type ComboItem,
} from "@/components/ui/combobox";
import { Label } from "@/components/ui/label";
import { fmtDate } from "@/lib/format";
import { cn } from "@/lib/utils";
import { PresidentAvatar } from "./PresidentAvatar";
import { fmtDay, isoDay, presidentAt, type MergedTerm } from "./shared";
import { TODAY } from "./state";

export type GazettePickerProps = {
  /** "From" or "To" */
  label: string;
  /** the chosen day, ISO */
  value: string;
  /** the day chosen in the other picker, ISO (shown disabled with "already chosen") */
  other: string;
  /** the gazettes that can be chosen, newest first */
  options: Instrument[];
  terms: MergedTerm[];
  onChange(iso: string): void;
};

/** What the row's data carries: the gazette (null for a free date) and the day. */
type Choice = { iso: string; inst: Instrument | null };

const MONTHS = [
  "january",
  "february",
  "march",
  "april",
  "may",
  "june",
  "july",
  "august",
  "september",
  "october",
  "november",
  "december",
];
const KIND_WORDS: Record<Instrument["kind"], string[]> = {
  baseline: ["full list", "full lists", "baseline", "list of ministries"],
  supplement: ["additional list", "supplement", "supplementary", "list"],
  amendment: ["change", "amendment", "amended"],
};
const pad = (n: number) => String(n).padStart(2, "0");

/** Every spelling of a gazette a person might type. */
function keywordsOf(i: Instrument, term: MergedTerm | null, kindWord: string): string[] {
  const [y, m, d] = i.effective_from.split("-").map(Number);
  const long = MONTHS[m - 1];
  const short = long.slice(0, 3);
  const [a, b] = i.number.split("/");
  const names = term
    ? [term.name, term.short_name, ...term.name.split(/\s+/)]
    : i.head_of_state
      ? [i.head_of_state, ...i.head_of_state.split(/\s+/)]
      : [];
  return [
    i.number,
    `${a} ${b}`,
    `${a}${b}`,
    a,
    i.doc_id,
    `${d} ${short} ${y}`,
    `${d} ${long} ${y}`,
    `${short} ${d} ${y}`,
    i.effective_from,
    `${pad(d)}/${pad(m)}/${y}`,
    fmtDate(i.effective_from, "medium"),
    fmtDate(i.effective_from, "long"),
    kindWord,
    `${short} ${y}`,
    `${long} ${y}`,
    String(y),
    ...names,
    ...KIND_WORDS[i.kind],
  ];
}

/**
 * The whole phrase wins ("2412 08", "nov 2024"); otherwise every word must be found somewhere (so "sirisena 2015" works).
 * A query that is a full date matches only that exact date, so "2024-11-25" does not drag in every 2024 gazette.
 */
export function pickerFilter(
  value: string,
  search: string,
  keywords: string[] = [],
): number {
  const q = normalize(search);
  if (!q) return 1;
  if ([value, ...keywords].some((h) => normalize(h).includes(q))) return 3;
  if (/^\d{4} \d{1,2} \d{1,2}$/.test(q) || /^\d{1,2} \d{1,2} \d{4}$/.test(q))
    return 0;
  // each word must sit inside one keyword; words are not glued together ("24 12 2018" must not answer "2412")
  const hay = [value, ...keywords].map(normalize)
  const tokens = q.split(' ')
  return tokens.every((t) => hay.some((h) => h.includes(t))) ? 1 : 0;
}

/** "12 Mar 2021", "2021-03-12", "12/03/2021" or "Mar 12 2021" as an ISO day; null when it is not a whole, real date. */
export function parseFreeDate(q: string): string | null {
  const s = q.trim().toLowerCase().replace(/,/g, " ").replace(/\s+/g, " ");
  let y = 0;
  let m = 0;
  let d = 0;
  const monthOf = (w: string) =>
    w.length >= 3 ? MONTHS.findIndex((x) => x.startsWith(w)) + 1 : 0;
  let r: RegExpMatchArray | null;
  if ((r = s.match(/^(\d{4})[-/. ](\d{1,2})[-/. ](\d{1,2})$/)))
    [y, m, d] = [+r[1], +r[2], +r[3]];
  else if ((r = s.match(/^(\d{1,2})[-/. ](\d{1,2})[-/. ](\d{4})$/)))
    [d, m, y] = [+r[1], +r[2], +r[3]];
  else if ((r = s.match(/^(\d{1,2}) ?([a-z]{3,9})\.? (\d{4})$/)))
    [d, m, y] = [+r[1], monthOf(r[2]), +r[3]];
  else if ((r = s.match(/^([a-z]{3,9})\.? (\d{1,2}) (\d{4})$/)))
    [m, d, y] = [monthOf(r[1]), +r[2], +r[3]];
  if (!y || !m || !d) return null;
  const dt = new Date(y, m - 1, d, 12);
  if (dt.getFullYear() !== y || dt.getMonth() !== m - 1 || dt.getDate() !== d)
    return null;
  return isoDay(dt);
}

export function GazettePicker({
  label,
  value,
  other,
  options,
  terms,
  onChange,
}: GazettePickerProps) {
  const { t } = useTranslation("government");
  const id = useId();
  const years = (term: MergedTerm) =>
    term.to
      ? t("picker.years", { from: term.from.slice(0, 4), to: term.to.slice(0, 4) })
      : t("picker.since", { from: term.from.slice(0, 4) });
  const all = useQuery(instrumentsQuery());
  const total = all.data?.data.length ?? null;
  const start = options.length
    ? options[options.length - 1].effective_from
    : null;

  const groups = useMemo(() => {
    const byTerm = new Map<string, ComboItem<Choice>[]>();
    const loose: ComboItem<Choice>[] = [];
    for (const inst of options) {
      const term = presidentAt(terms, inst.effective_from);
      const item: ComboItem<Choice> = {
        value: `${inst.number} ${fmtDay(inst.effective_from)}`,
        keywords: keywordsOf(inst, term, t(`picker.kind.${inst.kind}`)),
        disabled:
          inst.effective_from === other && inst.effective_from !== value,
        data: { iso: inst.effective_from, inst },
      };
      if (term) byTerm.set(term.from, [...(byTerm.get(term.from) ?? []), item]);
      else loose.push(item);
    }
    const out: ComboGroup<Choice>[] = [...terms]
      .sort((a, b) => b.from.localeCompare(a.from))
      .filter((x) => byTerm.has(x.from))
      .map((x) => ({
        key: x.from,
        heading: (
          <span className="flex items-center gap-2 font-sans text-xs tracking-normal text-ink normal-case">
            <PresidentAvatar person={x} size={20} />
            <span className="font-semibold">{x.name}</span>
            <span className="font-normal text-ink3">{years(x)}</span>
          </span>
        ),
        items: byTerm.get(x.from) ?? [],
      }));
    if (loose.length)
      out.push({ key: "other", heading: t("picker.other"), items: loose });
    return out;
  }, [options, terms, other, value, t]);

  // the first option on the chosen day (three gazettes can share one day)
  const selectedValue = useMemo(
    () =>
      groups.flatMap((g) => g.items).find((i) => i.data.iso === value)?.value ??
      null,
    [groups, value],
  );

  const dynamicItems = useCallback(
    (q: string): ComboItem<Choice>[] => {
      const iso = parseFreeDate(q);
      if (
        !iso ||
        iso > TODAY ||
        (start && iso < start) ||
        options.some((o) => o.effective_from === iso)
      )
        return [];
      return [
        {
          value: t("picker.useValue", { date: fmtDay(iso) }),
          disabled: iso === other,
          data: { iso, inst: null },
        },
      ];
    },
    [options, other, start, t],
  );

  const face = (iso: string) => {
    const t = presidentAt(terms, iso);
    return t ? (
      <PresidentAvatar person={t} size={20} className="shrink-0" />
    ) : null;
  };

  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <Label htmlFor={id} className="text-xs font-medium text-ink2">
        {label}
      </Label>
      <Combobox<Choice>
        id={id}
        label={label}
        triggerLabel={`${label}, ${fmtDay(value)}`}
        description={t("picker.desc", { label: label.toLowerCase() })}
        value={selectedValue}
        onChange={(it) => onChange(it.data.iso)}
        groups={groups}
        dynamicItems={dynamicItems}
        filter={pickerFilter}
        placeholder={t("picker.placeholder")}
        emptyText={t("picker.empty")}
        footer={total ? t("picker.footerCount", { shown: options.length, total }) : t("picker.footer")}
        triggerClassName="h-11 sm:h-10 data-[state=open]:border-line2 data-[state=open]:ring-2 data-[state=open]:ring-ring/20"
        renderValue={(sel) => {
          const inst = sel?.data.inst ?? null;
          return (
            <>
              {face(value)}
              <span className="t-num font-medium text-ink">
                {fmtDay(value)}
              </span>
              {inst ? (
                <span className="font-mono text-xs text-ink2">
                  {t("stamp.name", { number: inst.number })}
                </span>
              ) : (
                <span className="text-xs text-ink2">{t("picker.anyDay")}</span>
              )}
            </>
          );
        }}
        renderItem={(it, { selected }) => {
          const { inst, iso } = it.data;
          if (!inst) {
            return (
              <span className="block">
                <span className="font-medium text-ink">{t("picker.use", { date: fmtDay(iso) })}</span>
                <span className="block text-xs text-ink2">
                  {t("picker.useNote")}
                </span>
              </span>
            );
          }
          return (
            <span
              className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1"
              aria-current={selected || undefined}
            >
              <span className="flex items-center gap-2">
                <span className="t-num font-medium text-ink">
                  {fmtDay(iso)}
                </span>
                <span className="font-mono text-xs text-ink2">
                  {t("stamp.name", { number: inst.number })}
                </span>
              </span>
              <span className="flex items-center gap-2">
                <Badge
                  variant="neutral"
                  className={cn(
                    "px-1.5 py-0 text-[11px]",
                    inst.kind === "baseline" && "text-ink",
                  )}
                >
                  {t(`picker.kind.${inst.kind}`)}
                </Badge>
                <span className="text-right text-xs text-ink2 t-num">
                  {it.disabled
                    ? t("picker.chosen")
                    : t("countPair", {
                        ministries: t("count.ministries", { count: inst.portfolios }),
                        institutions: t("count.institutions", { count: inst.institutions }),
                      })}
                </span>
              </span>
            </span>
          );
        }}
      />
    </div>
  );
}
