//! Search cases: one request, a cursor walk or a start/rows walk, sent to both sides,
//! compared, and shrunk when they differ.

use serde_json::Value;

use crate::compare::{self, Norm, Outcome};
use crate::grammar::Query;
use crate::http::{Req, Resp, encode_param, encode_www_form};
use crate::schema::Index;
use crate::side::Side;

#[derive(Clone, Debug)]
pub enum Walk {
    One,
    /// `cursorMark=*`, then each `nextCursorMark`, until the mark comes back unchanged.
    Cursor,
    /// `start=0,rows,2*rows...` until a page is empty.
    Stream(usize),
}

#[derive(Clone, Debug)]
pub enum Q {
    Tree(Query),
    /// Query text, encoded when sent.
    Text(String),
    /// Already encoded (`a:(b+OR+c)`).
    Raw(String),
}

impl Q {
    fn encoded(&self) -> String {
        match self {
            Q::Tree(q) => encode_param(&q.text()),
            Q::Text(t) => encode_param(t),
            Q::Raw(r) => r.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Case {
    pub label: String,
    pub index: Index,
    pub walk: Walk,
    pub q: Q,
    /// Raw `k=v` segments after `q` and `wt`, empty ones included (`&&`).
    pub params: Vec<String>,
}

pub fn segments(pairs: &[(String, String)]) -> Vec<String> {
    pairs
        .iter()
        .map(|(k, v)| {
            if k.is_empty() {
                String::new()
            } else {
                format!("{k}={}", encode_param(v))
            }
        })
        .collect()
}

pub struct Run {
    pub urls: Vec<String>,
    pub pages: Vec<Resp>,
}

const MAX_PAGES: usize = 1000;

impl Case {
    fn url(&self, side: &Side, extra: &[String]) -> String {
        let mut url = side.url(&format!(
            "/search/query/{}?q={}&wt=json",
            side.name_of(self.index),
            self.q.encoded()
        ));
        for s in extra.iter().chain(&self.params) {
            url.push('&');
            url += s;
        }
        url
    }

    pub fn query_string(&self) -> String {
        self.params.join("&")
    }

    pub fn run(&self, side: &Side) -> Run {
        let mut run = Run {
            urls: Vec::new(),
            pages: Vec::new(),
        };
        let mut fetch = |extra: Vec<String>| {
            let url = self.url(side, &extra);
            let resp = side.send(&Req::get(&url));
            run.urls.push(url);
            run.pages.push(resp.clone());
            resp
        };
        match self.walk {
            Walk::One => {
                fetch(Vec::new());
            }
            Walk::Cursor => {
                let mut mark = "*".to_string();
                for _ in 0..MAX_PAGES {
                    let resp = fetch(vec![format!("cursorMark={}", encode_www_form(&mark))]);
                    let next = resp.json().and_then(|j| {
                        j.get("nextCursorMark")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    });
                    match next {
                        Some(next) if resp.status == 200 && next != mark => mark = next,
                        _ => break,
                    }
                }
            }
            Walk::Stream(rows) => {
                for page in 0..MAX_PAGES {
                    let resp = fetch(vec![
                        format!("rows={rows}"),
                        format!("start={}", page * rows),
                    ]);
                    let empty = resp
                        .json()
                        .and_then(|j| {
                            j.pointer("/response/docs")
                                .and_then(Value::as_array)
                                .map(Vec::is_empty)
                        })
                        .unwrap_or(true);
                    if resp.status != 200 || empty {
                        break;
                    }
                }
            }
        }
        run
    }

    pub fn compare(&self, r: &Run, c: &Run, norm: &Norm) -> Outcome {
        let qs = match self.walk {
            Walk::Stream(rows) => format!("rows={rows}&{}", self.query_string()),
            _ => self.query_string(),
        };
        match self.walk {
            Walk::One => compare::search(&qs, &r.pages[0], &c.pages[0], norm),
            Walk::Cursor => compare::cursor_walk(&qs, &r.pages, &c.pages, norm),
            Walk::Stream(_) => compare::pages(&qs, &r.pages, &c.pages, norm),
        }
    }

    /// Simpler variants: one parameter less, one sort key less, a simpler query.
    pub fn shrink(&self) -> Vec<Case> {
        let mut out = Vec::new();
        for i in 0..self.params.len() {
            let mut c = self.clone();
            c.params.remove(i);
            out.push(c);
            if let Some(sort) = self.params[i].strip_prefix("sort=") {
                let keys: Vec<&str> = sort.split(',').collect();
                for j in 0..keys.len().saturating_sub(1) {
                    let mut kept = keys.clone();
                    kept.remove(j);
                    let mut c = self.clone();
                    c.params[i] = format!("sort={}", kept.join(","));
                    out.push(c);
                }
            }
        }
        if let Walk::Stream(_) | Walk::Cursor = self.walk {
            let mut c = self.clone();
            c.walk = Walk::One;
            c.params.retain(|p| !p.starts_with("cursorMark="));
            out.push(c);
        }
        if let Q::Tree(q) = &self.q {
            for q in q.shrink() {
                out.push(Case {
                    q: Q::Tree(q),
                    ..self.clone()
                });
            }
        }
        out
    }

    pub fn describe(&self) -> String {
        match &self.q {
            Q::Tree(q) => q.text(),
            Q::Text(t) => t.clone(),
            Q::Raw(r) => r.clone(),
        }
    }
}

/// The usual query forms, each combined with usual sets of parameters.
pub fn corpus() -> Vec<Case> {
    use Index::*;
    let repairs = [
        "*:*",
        "repair_stage:sold",
        "repair_stage:(to_be_checked+OR+sold+OR+canceled)",
        "type:line+AND+detail_depot_id:100+AND+!(repair_stage:(to_be_checked+OR+sold+OR+canceled))",
        "detail_depot_id:(100+OR+200)+AND+detail_sourcing_kind_id:kind7+AND+repair_stage:parts_held_main_warehouse",
        "_yz_rk:l0001+AND+repair_stage:(parts_sent_main_warehouse+OR+parts_ordered+OR+to_be_returned)",
        "_yz_rk:l0003+AND+repair_stage:(to_be_checked)",
        "_yz_rk:*001*",
        "_yz_rk:*",
        "detail_docket_number:REF%5C-001",
        "(detail_docket_number:*REF%5C-00*+OR+_yz_rk:*REF%5C-00*)",
        "(detail_docket_number:*a%5C%3Ab*+OR+_yz_rk:*a%5C%3Ab*)",
        "repair_stage:(sold+OR+canceled)+AND+changed_dt:[*+TO+2022-06-30T23:00:00.00000Z]",
        "detail_received_dt:[2020%5C-01%5C-01T00%5C%3A00%5C%3A00Z+TO+2022%5C-01%5C-01T00%5C%3A00%5C%3A00Z]+AND+detail_depot_id:100",
        "detail_received_dt:[2020-01-01T00:00:00Z+TO+*]+AND+-repair_stage:(deleted+OR+expired+OR+canceled+OR+sold+OR+fulfilled)",
        "detail_rider_id:(c1+OR+c2)+AND+repair_stage:(-(canceled+OR+sold+OR+fulfilled+OR+deleted+OR+expired))",
        "detail_rider_id:(c1+OR+c%5C+5+OR+c%5C-4)",
        "detail_part_code_id:(abc+OR+Abc+OR+ABC+OR+abc)",
        "detail_part_code_id:(part%5C%2B1)",
        "-repair_stage:(canceled+OR+sold+OR+fulfilled+OR+deleted+OR+expired)",
        "detail_depot_id:(100)+AND+detail_sourcing_kind_id:kind7",
        "detail_depot_id:100",
        "detail_rider_id:%22%22",
        "(detail_rider_id:%22%22+OR+detail_rider_id:c1+OR+detail_rider_id:c2)",
        "changed_dt:[2019-01-01T00:00:00Z+TO+2023-01-01T00:00:00Z]",
        "detail_received_dt:[*+TO+NOW]",
    ];
    let frame_orders = [
        "detail_public_status_id:(stage1)+AND+detail_frame_deadline_dt:[*+TO+NOW]",
        "detail_public_status_id:stage6",
        "repair_stage:deleted+AND+-detail_frame_closing_reason_id:[*+TO+*]",
        "detail_depot_id:100+AND+repair_stage:allocated+AND+detail_part_chosen_stock:in_depot",
        "detail_depot_id:100+AND+!(repair_stage:allocated+AND+detail_part_chosen_stock:in_depot)",
        "-detail_public_status_id:(stage7+OR+stage8)",
        "(detail_public_status_id:stage7+AND+detail_frame_closing_reason_id:(reason1+OR+reason2))",
        "type:frame+AND+(detail_frame_grade:(hot+OR+cold)+OR+(*:*+-detail_frame_grade:*))",
        "_yz_rk:*001*+AND+detail_depot_id:(100+OR+200)",
        "detail_received_dt:[2020-01-01T00:00:00Z+TO+2023-01-01T00:00:00Z]+AND+repair_stage:fulfilled",
        "repair_stage:fulfilled+AND+changed_dt:[2019-01-01T00:00:00Z+TO+NOW]",
        "detail_opened_by_id:u1",
        "detail_frame_paints:(red+OR+blue)",
        "-repair_stage:(fulfilled+OR+deleted+OR+expired)",
        "detail_depot_country:(FR+OR+JP)+AND+detail_depot_id:(100+OR+200)",
        "(detail_rider_id:c1)+AND+detail_public_status_id:stage3",
        "_yz_rk:w0002+AND+detail_public_status_id:stage1",
    ];
    let paint_jobs = [
        "detail_paint_order_id:po1+AND+NOT+repair_stage:canceled",
        "repair_stage:paint_ordered+AND+detail_process:spray+AND+detail_paint_ordered_dt:[*+TO+NOW-7DAY]",
        "detail_paint_ordered_dt:[*+TO+NOW-30DAYS]+AND+repair_stage:paint_ordered+AND+detail_process:powder",
        "detail_process:powder",
        "repair_stage:canceled",
        "(detail_docket_number:*REF%5C-00*+OR+_yz_rk:*REF%5C-00*)",
        "_yz_rk:p0001",
        "-repair_stage:(expired)",
        "detail_step_log_stage_id:*",
        "detail_rider_id:(c1+OR+c2)",
    ];
    let facet_fields = |index: Index| match index {
        RepairLines => ("detail_sourcing_target_depot_id", "repair_stage"),
        FrameOrders => ("detail_frame_paints", "detail_depot_country"),
        PaintJobs => ("detail_process", "detail_depot_id"),
    };
    let mut cases = Vec::new();
    let all = repairs
        .iter()
        .map(|q| (RepairLines, q))
        .chain(frame_orders.iter().map(|q| (FrameOrders, q)))
        .chain(paint_jobs.iter().map(|q| (PaintJobs, q)));
    for (index, q) in all {
        let case = |label: &str, walk: Walk, params: &str| Case {
            label: format!("corpus {label}"),
            index,
            walk,
            q: Q::Raw(q.to_string()),
            params: params.split('&').map(str::to_owned).collect(),
        };
        let (f1, f2) = facet_fields(index);
        cases.extend([
            case("search", Walk::One, "rows=100000&start=0&sort=_yz_rk+desc&fl=_yz_rk"),
            case(
                "search sorted page",
                Walk::One,
                "rows=20&start=20&sort=detail_received_dt+desc,detail_rushed+desc,detail_ready+desc,_yz_rk+asc&fl=detail_rider_id,_yz_rk",
            ),
            case(
                "search sort without unique key",
                Walk::One,
                "rows=100000&start=0&sort=detail_received_dt+desc,detail_rushed+desc,detail_ready+desc&fl=_yz_rk",
            ),
            case("search rows=0", Walk::One, "rows=0&start=0&sort=_yz_rk+desc&fl=_yz_rk"),
            case("all fields", Walk::One, "rows=200&start=0&sort=_yz_rk+desc"),
            case("start/rows walk", Walk::Stream(50), "sort=_yz_rk+desc&fl=_yz_rk"),
            case("cursor walk", Walk::Cursor, "rows=37&sort=_yz_id+asc&fl=_yz_rk"),
            case(
                "cursor walk with sort",
                Walk::Cursor,
                "rows=37&sort=_yz_id+asc,detail_received_dt+desc&fl=_yz_rk,detail_rider_id",
            ),
            case(
                "facets",
                Walk::One,
                &format!(
                    "rows=100000&start=0&sort=_yz_rk+desc&fl=_yz_rk&facet=true&facet.field={f1}&facet.field={f2}&facet.mincount=0&facet.limit=-1&facet.sort=_yz_rk+desc&&facet.pivot.mincount=-1"
                ),
            ),
            case(
                "facet mincount 1",
                Walk::One,
                &format!(
                    "rows=100000&start=0&sort=_yz_rk+desc&fl={f1},_yz_rk&facet=true&facet.field={f1}&facet.mincount=1&facet.limit=-1&facet.sort=_yz_rk+desc&&facet.pivot.mincount=-1"
                ),
            ),
        ]);
        if index == RepairLines {
            for start in [0, 3] {
                cases.push(case(
                    "group.main",
                    Walk::One,
                    &format!(
                        "rows=5&start={start}&sort=_yz_rk+desc&fl=detail_ticket_id&group=true&group.field=detail_ticket_id&group.main=true&facet=true&facet.field=detail_ticket_id&facet.mincount=1&facet.limit=-1&facet.sort=_yz_rk+desc&&facet.pivot.mincount=-1"
                    ),
                ));
            }
            cases.push(case(
                "group.main all",
                Walk::One,
                "rows=100000&start=0&sort=_yz_rk+desc&fl=detail_ticket_id&group=true&group.field=detail_ticket_id&group.main=true&facet=true&facet.field=detail_ticket_id&facet.mincount=1&facet.limit=-1&facet.sort=_yz_rk+desc&&facet.pivot.mincount=-1",
            ));
        }
    }
    cases
}
