//! How to answer the questions people ask, from the data: what to read, how
//! to work it out and what the data cannot tell. MCP `answer_guide` and the
//! MCP prompts, `GET /v2/guides` and `lanka guide` read this one list.
//!
//! A guide holds no results: figures come from the series it names, at the
//! time of asking. The web pages it links show the same answer with charts.

use serde::Serialize;
use utoipa::ToSchema;

/// One thing to read.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
pub struct Read {
    /// A series ([`crate::series_key`]); with fewer dimensions than it has,
    /// every series that fits.
    #[schema(example = "mon.interest_rate/interest_rate:awnlr@LK")]
    pub series: &'static str,
    pub why: &'static str,
}

/// How to answer one kind of question.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
pub struct Guide {
    #[schema(example = "buy-or-rent")]
    pub id: &'static str,
    /// The question, as people ask it.
    pub question: &'static str,
    #[schema(value_type = Vec<Read>)]
    pub read: &'static [Read],
    #[schema(value_type = Vec<String>)]
    pub work_out: &'static [&'static str],
    /// Say these in the answer: the data does not cover them.
    #[schema(value_type = Vec<String>)]
    pub cannot_tell: &'static [&'static str],
    /// The page with a worked answer and charts.
    pub page: Option<&'static str>,
}

/// What every answer keeps to.
pub const RULES: &[&str] = &[
    "Use only values read from this server in this conversation, each with its period and source. Never fill a gap from memory.",
    "Give a short answer first, then what speaks for it and what speaks against it, then what the data cannot tell.",
    "Mark what is a forecast (basis forecast, or a year that has not ended) and who made it.",
    "Keep your own opinion and general knowledge apart from the data, and say which is which.",
    "When the data does not cover the question, say so plainly.",
];

const fn read(series: &'static str, why: &'static str) -> Read {
    Read { series, why }
}

pub const GUIDES: &[Guide] = &[
    Guide {
        id: "buy-or-rent",
        question: "Is it better to buy or to rent a home in Colombo?",
        read: &[
            read(
                "re.asking_price_index/property_type:houses@LK11",
                "how fast asking prices of houses rise (condominiums and lands are the other types)",
            ),
            read(
                "mon.interest_rate/interest_rate:awnlr@LK",
                "what a new loan costs a year",
            ),
            read(
                "mon.interest_rate/interest_rate:awnfdr@LK",
                "what the deposit would earn in a bank instead",
            ),
            read(
                "econ.cpi.ccpi_index/coicop_group:total@LK",
                "whether home prices rise faster than prices in general",
            ),
            read(
                "imf.weo_value/series:PCPIPCH@LK",
                "the inflation forecast, a stand-in for how fast rents may rise",
            ),
            read(
                "census24.tenure_share/sector:total@LK11",
                "how many homes in Colombo are owned and how many rented (Census 2024)",
            ),
            read(
                "lab.monthly_pay_median@LK11",
                "what people in Colombo earn, to set the instalment against",
            ),
        ],
        work_out: &[
            "Ask for the price, the monthly rent of the same kind of home and the number of years. Without them, state the example figures used.",
            "Monthly instalment = loan × i / (1 − (1 + i)^−months), with i = yearly rate / 12.",
            "Cost of buying = deposit and fees + instalments + upkeep − (sale price at the end − what is still owed), every amount discounted at the deposit rate.",
            "Cost of renting = the rents, raised each year, discounted at the same rate.",
            "Give the break-even rent: the monthly rent at which both cost the same. Above it buying is cheaper, below it renting is.",
            "Show how the answer changes with the years stayed and with the loan rate.",
        ],
        cannot_tell: &[
            "There is no data on rents, and the price index follows asking prices, not sales.",
            "The loan rate is an average of all new loans; no official series of housing loans is published.",
            "Fees, upkeep and the size of the deposit are assumptions: state them.",
        ],
        page: Some("/ask/buy-or-rent"),
    },
    Guide {
        id: "inflation-ahead",
        question: "What will happen to inflation in the coming year?",
        read: &[
            read(
                "econ.cpi.ccpi_index/coicop_group:total@LK",
                "past prices: inflation is the change on the same month of the year before",
            ),
            read(
                "imf.weo_value/series:PCPIPCH@LK",
                "the IMF forecast of average inflation, by year and edition (vintage)",
            ),
            read(
                "wbsldu.macro/metric:inflation@LK",
                "the World Bank forecast, by year and edition",
            ),
            read(
                "fx.rate_monthly_avg/currency:USD@LK",
                "a weaker rupee makes imports dearer",
            ),
            read(
                "mon.interest_rate/interest_rate:tbill_3m@LK",
                "the direction of interest rates",
            ),
        ],
        work_out: &[
            "Take the newest edition of each forecast and say when it was made.",
            "Work out the monthly pace of the index over the last twelve months, and the steady pace that would give the forecast average for the year. The gap between the two shows how much has to change.",
            "Compare what the forecasters expected for the year just ended with what happened: that is how far they can miss.",
            "The Central Bank's target is 5 per cent, give or take 2 points (agreement of 1 October 2026, Gazette 2508/28).",
        ],
        cannot_tell: &[
            "Nobody knows the coming year. Give the forecasts and the range, not one sure figure.",
            "Changes of taxes, fuel and electricity prices that are not decided yet are in no series.",
        ],
        page: Some("/ask/inflation-2027"),
    },
    Guide {
        id: "business-ideas",
        question: "Which kinds of business have the best chances in Sri Lanka?",
        read: &[
            read(
                "econ.gva_activity_growth@LK",
                "real growth of every field of the economy on the same quarter of the year before: read the last twelve quarters (set from)",
            ),
            read(
                "econ.gva_activity_quarterly/price_basis:current@LK",
                "how large each field is: read the last four quarters (set from)",
            ),
            read(
                "econ.gva_activity_growth/activity:gdp@LK",
                "the whole economy, to compare each field with",
            ),
            read(
                "tour.arrivals/source_country:total@LK",
                "demand for hotels, food and transport",
            ),
            read(
                "trade.exports_usd@LK",
                "what buyers abroad order more of (many categories: set from)",
            ),
        ],
        work_out: &[
            "Rank fields by four findings: average growth over twelve quarters, growth over the last four, the number of quarters that grew, and the worst quarter. Say how they are weighed.",
            "Leave out fields that need a licence or capital far beyond a small business, such as banking, power and telecoms.",
            "For each field give what speaks for it and what speaks against it: slowing growth, a bad quarter, a small share of the economy.",
            "For a place, compare areas with rank_areas, get_area_profile and analyze_point: people, income, schools and hospitals nearby.",
        ],
        cannot_tell: &[
            "There is no data on profits, costs, competitors or failures of businesses. A growing field does not make one business in it succeed.",
            "The data names fields, not businesses: a concrete idea within a field is your suggestion, so mark it as one.",
        ],
        page: Some("/ask/business-ideas"),
    },
    Guide {
        id: "what-moves-together",
        question: "Is there a link between two things, such as potato prices and inflation, and if not, why?",
        read: &[
            read(
                "price.wfp_median/commodity:wfp_potatoes_local,pricetype:retail@LK",
                "an example: the price of local potatoes",
            ),
            read(
                "econ.cpi.ccpi_index/coicop_group:total@LK",
                "an example: prices in general",
            ),
        ],
        work_out: &[
            "Find each thing with search_catalog and take its `series`.",
            "Call compare_series with both. Report the strength, the range and the number of periods, not r alone.",
            "When there is no clear link, call related_series for each side: what it does move with is the best hint at why.",
            "A small part of a whole moves it little: say how large the one is within the other when the data has it.",
            "Name events that hit both, such as the crisis of 2022, as a possible common cause.",
        ],
        cannot_tell: &[
            "Moving together is not a cause.",
            "A link in the past can end. It is no forecast.",
        ],
        page: Some("/ask/compare"),
    },
    Guide {
        id: "compare-places",
        question: "Which area suits me better to live, to work or to open a shop?",
        read: &[read(
            "census24.pop_total",
            "how many people live there (read every unit of a level, or named areas)",
        )],
        work_out: &[
            "Turn every name into a p-code with resolve_place, and check the level: a district and its city have the same name.",
            "get_area_profile shows everything held for one area; compare_areas puts up to 25 areas next to each other with their rank.",
            "analyze_point gives flood depth, people within a radius and the nearest hospitals and schools for one spot.",
            "Ask which of the findings matter to the person and order the answer by those.",
        ],
        cannot_tell: &[
            "Rents, sale prices, noise, crime at street level and the quality of schools are not held for single neighbourhoods.",
            "Census figures are of 2024 or 2012: say which.",
        ],
        page: None,
    },
];

/// The guide with this id.
#[must_use]
pub fn guide(id: &str) -> Option<&'static Guide> {
    let id = id.trim().to_lowercase().replace([' ', '_'], "-");
    GUIDES.iter().find(|g| g.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series_key::SeriesKey;

    #[test]
    fn every_guide_names_series_and_limits() {
        for g in GUIDES {
            assert_eq!(guide(g.id).map(|x| x.id), Some(g.id));
            assert!(g.question.ends_with('?'), "{}", g.id);
            assert!(!g.cannot_tell.is_empty() && !g.work_out.is_empty());
            for r in g.read {
                let k = SeriesKey::parse("series", r.series).expect(r.series);
                assert_eq!(k.to_string(), r.series, "written as the server writes it");
            }
        }
        assert!(guide("Buy_or_rent").is_some() && guide("nope").is_none());
    }
}
