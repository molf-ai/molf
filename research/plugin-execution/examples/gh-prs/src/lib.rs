//! gh-prs — pull requests where I am the author or a reviewer, one panel per
//! window, each filtered by the repository of its own context.
//!
//! Reads top to bottom: identifiers, settings, state, the loop, the panel, then
//! the three jobs that do the waiting. `update` never blocks: the two things
//! that take minutes — the device-flow poll and a paginated fetch — live in
//! jobs, where blocking is the whole point.

use molf::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

molf::messages!("i18n");

const CLIENT_ID: &str = "Iv1.molf-gh-prs";
/// Not a file in the data dir: that dir is preopened to every process this
/// plugin starts and goes into backups with the cache. The host keeps secrets
/// in `state/secrets/gh-prs.json`, 0600, and redacts the value from every
/// channel it ever writes.
const TOKEN: &str = "github/token";
/// One document in the plugin's state store: what the person has been told.
const TOLD: &str = "told";

/// Action ids. Declared once, referenced by type: `Act::Approve` in the panel
/// and `Act::Approve` in the loop are the same thing by construction, and a
/// misspelled one does not compile instead of being swallowed by `_ => {}`.
#[derive(Act)]
enum Act { SignIn, Refresh, Approve, Request, Merge, Checkout, OpenWeb, OpenBrowser }

/// Timer tags.
#[derive(Tag)]
enum Alarm { Poll, Retry }

/// Job tags. Separate on purpose: `cancel_tag` takes one of these, so «nobody
/// is looking» can stop the list without stopping a sign-in the person is
/// halfway through or a merge already on its way to GitHub.
#[derive(Tag)]
enum Work { Prs, Auth, Write }

/// Idempotency keys for the two halves of a checkout.
#[derive(Tag)]
enum Once { Fetch(String), Switch(String) }

/// Part ids. The derive spells `Card(id)` as `card:<id>`, and — the reason this
/// is a type and not a `format!` — the review *form* and the review *tab* are
/// two variants, where two string literals were one name used twice.
#[derive(Tag)]
enum Part { Root, Auth, ReviewForm, Review, Mine, All, Card(String), Files(String) }

#[derive(Settings, PartialEq)]
struct Cfg {
    interval_s: u64,
    orgs: Vec<String>,
    /// `github.com` or an Enterprise host; it decides every URL below.
    gh_host: String,
}

#[molf::plugin]
struct GhPrs {
    cfg: Cfg,
    auth: Auth,
    /// One list for every window: which of them a window shows is a property of
    /// its context, not of the data (req. 6).
    prs: Vec<Pr>,
    /// From the one request GitHub answers 304 to; see `fetch_prs`.
    etag: Option<String>,
    /// What the person has already been told, loaded from the state store at
    /// start, so a daemon restart neither repeats yesterday's failures nor
    /// swallows what changed while it was down (req. 5).
    told: BTreeMap<String, Told>,
    offline_since: Option<Moment>,
    net_backoff: Backoff,
    rate_limited_until: Option<Moment>,
}

enum Auth { Anonymous, Pending(Flow), Ready }
#[derive(Serialize, Deserialize)] struct Told { review_requested: bool, ci: Ci }

impl Plugin for GhPrs {
    fn new(cx: &mut Cx<Self>) -> Self {
        let told = cx.store().get(TOLD).unwrap_or_default();
        // A token in the host's store is the only thing that distinguishes
        // "signed in" from "not": there is no session state of our own to lose.
        let auth = match cx.secrets().get(TOKEN) { Ok(Some(_)) => Auth::Ready, _ => Auth::Anonymous };
        Self { cfg: cx.settings(), auth, prs: vec![], etag: None, told,
               offline_since: None, net_backoff: Backoff::exponential(ms(5_000), ms(600_000)),
               rate_limited_until: None }
    }

    fn update(&mut self, ev: Event, cx: &mut Cx<Self>) -> Result<()> {
        match ev {
            // Four events, one question: is anyone looking, and at what. The map
            // of open views is the host's, and `render` reads each window's
            // repository from its own context — so none of this is state here.
            Event::View { view, event } => match event {
                ViewEvent::Opened { .. } | ViewEvent::Context { .. }
                | ViewEvent::Visible(_) | ViewEvent::Closed => self.gate(cx)?,
                ViewEvent::Action { id: Act::SignIn, .. } => self.sign_in(cx)?,
                ViewEvent::Action { id: Act::Refresh, .. } => self.refresh(cx)?,
                ViewEvent::Action { id: Act::Approve, rows, .. } => self.write(&rows, What::Approve, cx)?,
                // The confirmation happened in the host: this arm only ever runs
                // after the second press, so there is no pending state here (req. 4).
                ViewEvent::Action { id: Act::Merge, rows, .. } => self.write(&rows, What::Merge, cx)?,
                ViewEvent::Action { id: Act::Checkout, rows, .. } => self.checkout(view, &rows, cx)?,
                ViewEvent::Submit { part: Part::ReviewForm, row, fields } => self.review(view, row, fields, cx)?,
                _ => {}
            },
            // `sign-in` is declared with `context = "none"` in the manifest, so
            // from the palette it arrives without a window, unlike its twin on
            // the empty panel above.
            Event::Host(HostEvent::Command(Act::SignIn)) => self.sign_in(cx)?,
            Event::Timer(Alarm::Poll | Alarm::Retry) => self.refresh(cx)?,
            // A changed host or filter invalidates the ETag along with the data:
            // a conditional request against the old one would answer 304 about a
            // question we are no longer asking.
            Event::Host(HostEvent::Config) => {
                self.cfg = cx.settings();
                self.etag = None;
                self.gate(cx)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn render(&self, view: &View, ui: &mut Ui) {
        if let Auth::Pending(f) = &self.auth {
            // A detail, not a modal: the code stays readable while the person
            // walks to the browser, and the link is a host action, so opening a
            // URL never becomes a process of ours (req. 1).
            ui.detail(Part::Auth).title(m!(device_flow_title))
                .pair(m!(f_code), d!(&f.user_code)).copy()
                .pair(m!(f_url), d!(&f.verification_uri))
                .pair(m!(f_expires), span(f.expires_in))
                .actions([act(Act::OpenBrowser, m!(open_browser)).link(&f.verification_uri)]);
            return ui.root(Part::Auth);
        }
        // The moment is an argument of the sentence, not a field of the banner:
        // «4 minutes ago» is declined and localised by the host, and a banner
        // with no slot for it would simply never show it.
        if let Some(since) = self.offline_since {
            ui.notice("net", Tone::Warning, m!(offline_since, since = since));
        } else if let Some(until) = self.rate_limited_until {
            ui.notice("rl", Tone::Info, m!(rate_limited_until, until = until));
        }
        let repo = view.context().repo();
        // Selection belongs to the host: read where it is needed instead of
        // mirrored into a field, a `Notify::SELECTION` and an event branch.
        // Which tab is on screen is the host's business too, and no longer an
        // event — so the first tab holding a selection names the card.
        let picked = Tab::ALL.iter().find_map(|t| view.selection(t.part()).first().cloned());
        for t in Tab::ALL {
            ui.list(t.part())
                .search().select(Select::Single)
                .actions([act(Act::Approve, m!(approve)).key("a").at(ROW),
                          act(Act::Request, m!(request_changes)).form(Part::ReviewForm).at(ROW),
                          act(Act::Merge, m!(merge)).danger().confirm(m!(merge_question)).at(ROW),
                          act(Act::Checkout, m!(checkout)).key("c").at(ROW),
                          act(Act::OpenWeb, m!(open_web)).link(|p: &Pr| p.url.clone()).at(ROW),
                          act(Act::Refresh, m!(refresh)).at(PART),
                          act(Act::SignIn, m!(sign_in)).at(EMPTY)])
                .empty(match self.auth { Auth::Ready => m!(no_prs), _ => m!(sign_in_first) })
                .rows(self.prs.iter().filter(|p| t.keeps(p, repo)).map(|p| row(&p.id)
                    .title(d!(&p.title))
                    .subtitle(d!(&p.head))
                    .chips([p.ci.title()])
                    .tone(p.ci.tone())
                    .moment(p.updated)          // «3 minutes ago» is the host's to decline
                    // Only the selected row points at a card, because only the
                    // selected row has one: a reference to a part that is not in
                    // this snapshot is a render error, not an empty panel.
                    .detail((picked.as_deref() == Some(p.id.as_str())).then(|| Part::Card(p.id.clone())))));
        }
        // Only the selected card is built: one detail and one file list, never
        // three hundred parts nobody is looking at (req. 4).
        if let Some(p) = picked.as_deref().and_then(|k| self.pr(k)) {
            ui.list(Part::Files(p.id.clone())).rows(p.files.iter().map(|f| row(&f.path)
                .title(d!(&f.path))
                .chips([m!(file_stat, added = f.additions as i64, removed = f.deletions as i64)])));
            ui.detail(Part::Card(p.id.clone())).title(d!(&p.title))
                .pair(m!(f_repo), d!(&p.repo)).pair(m!(f_branch), d!(&p.head))
                .pair(m!(f_author), d!(&p.author)).pair(m!(f_checks), p.ci.title())
                .body(Part::Files(p.id.clone()));
        }
        ui.form(Part::ReviewForm, [field::multiline("body", m!(review_body), 6).required()]);
        ui.tabs(Part::Root, Tab::ALL.map(|t| tab(t.part(), t.title())
            .count(self.prs.iter().filter(|p| t.keeps(p, repo)).count() as u32)));
        ui.root(Part::Root);
    }
}

impl GhPrs {
    /// Background work follows the eye: a panel nobody can see has no business
    /// spending anyone's rate limit, and a panel that reappears is stale until
    /// proven otherwise (req. 3). Re-arming `poll` under the same tag replaces
    /// the timer, so a changed interval takes effect without a cancel.
    fn gate(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        if cx.views().any_visible() {
            cx.timer().every(ms(self.cfg.interval_s * 1000), Alarm::Poll);
            self.refresh(cx)
        } else {
            cx.timer().cancel(Alarm::Poll);
            // The list only. A cancelled handle never calls `then`, so nothing
            // will mistake this for a failure and paint «offline» on the way out.
            cx.cancel_tag(Work::Prs);
            Ok(())
        }
    }

    fn refresh(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        if !matches!(self.auth, Auth::Ready) { return Ok(()) }
        if self.rate_limited_until.is_some_and(|t| t > cx.now()) { return Ok(()) }
        let q = Query { host: self.cfg.gh_host.clone(), etag: self.etag.clone(), orgs: self.cfg.orgs.clone() };
        cx.job(fetch_prs, q).tag(Work::Prs).then(|this, cx, r| this.fetched(r, cx));
        Ok(())
    }

    /// The four answers a poll can give, in one place.
    fn fetched(&mut self, r: Result<Fetched>, cx: &mut Cx<Self>) -> Result<()> {
        match r {
            // The same backoff that says «offline, 4 minutes ago» decides when to
            // knock again, and stops widening at ten minutes (req. 7).
            Err(e) => {
                self.offline_since.get_or_insert(cx.now());
                if let Some(wait) = self.net_backoff.next() { cx.timer().after(wait, Alarm::Retry); }
                log::warn!(target: "poll", "fetch failed: {e}");
            }
            Ok(Fetched::Limited(until)) => {
                self.online();
                self.rate_limited_until = Some(until);
                cx.timer().after((until - cx.now()).max(ms(1_000)), Alarm::Retry);
            }
            Ok(Fetched::Unchanged) => self.online(), // 304: the cheapest possible poll
            Ok(Fetched::Fresh { prs, etag }) => {
                self.online();
                self.etag = etag;
                self.announce(&prs, cx)?;
                self.prs = prs;
            }
        }
        Ok(())
    }

    /// Compared against what is on disk, not against what is in memory, and
    /// written back before the new list replaces the old one (req. 5).
    fn announce(&mut self, fresh: &[Pr], cx: &mut Cx<Self>) -> Result<()> {
        for p in fresh {
            let was = self.told.get(&p.id);
            if p.review_requested && !was.is_some_and(|w| w.review_requested) {
                cx.shell().notify(Tone::Info, m!(assigned_reviewer, pr = p.title.as_str()));
            }
            if p.mine && p.ci == Ci::Failing && was.map(|w| w.ci) != Some(Ci::Failing) {
                cx.shell().notify(Tone::Warning, m!(ci_failed, pr = p.title.as_str()));
            }
        }
        self.told = fresh.iter().map(|p| (p.id.clone(), Told { review_requested: p.review_requested, ci: p.ci })).collect();
        // tmp, fsync, rename: a torn write here is not «slightly stale state»,
        // it is every pull request announced a second time.
        cx.store().set(TOLD, &self.told)?;
        Ok(())
    }

    fn sign_in(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let host = self.cfg.gh_host.clone();
        cx.net().post(format!("https://{host}/login/device/code"))
            .json(&json!({ "client_id": CLIENT_ID, "scope": "repo read:org" }))?
            .timeout(ms(10_000))
            .then(move |this, cx, res| {
                let mut f: Flow = res?.json()?;
                f.host = host;
                // The code has to be on screen before the waiting starts, so the
                // first request is a `then` and only the poll becomes a job.
                cx.job(poll_token, f.clone()).tag(Work::Auth).then(|this, cx, tok| {
                    // The token passes through guest memory exactly once, on its
                    // way into the host's store. Every later use is a `Secret`,
                    // which prints as Secret(***) and does not serialise.
                    cx.secrets().set(TOKEN, &tok?)?;
                    this.auth = Auth::Ready;
                    this.refresh(cx)
                });
                this.auth = Auth::Pending(f);
                Ok(())
            });
        Ok(())
    }

    /// `rows` carries the row under the cursor when nothing is selected, so the
    /// three write actions need nothing else to know what they act on.
    fn write(&mut self, rows: &[String], what: What, cx: &mut Cx<Self>) -> Result<()> {
        let Some(p) = rows.first().and_then(|k| self.pr(k)) else { return Ok(()) };
        let w = Write { host: self.cfg.gh_host.clone(), repo: p.repo.clone(), number: p.number, what };
        cx.job(write_pr, w).tag(Work::Write).then(|this, cx, r| {
            r?;
            this.etag = None; // our own write is exactly what a 304 would hide
            this.refresh(cx)
        });
        Ok(())
    }

    fn review(&mut self, view: ViewId, row: Option<String>, fields: Fields, cx: &mut Cx<Self>) -> Result<()> {
        // The host has already enforced `required`; what it cannot know is that
        // GitHub refuses a blank body on REQUEST_CHANGES. The draft survives, in
        // the window that typed it: a rejection is addressed to one form.
        let body = fields.get("body");
        if body.trim().is_empty() {
            return cx.view(view).reject(Part::ReviewForm, [("body", m!(review_body_required))]);
        }
        let body = body.to_owned();
        self.write(row.as_slice(), What::Request(body), cx)
    }

    /// Two steps that must not half-run, and the longest thing this plugin does:
    /// a named method, so the loop above stays a pattern and a call.
    fn checkout(&mut self, view: ViewId, rows: &[String], cx: &mut Cx<Self>) -> Result<()> {
        let Some(wt) = cx.views().get(view).and_then(|c| c.worktree()).map(str::to_owned)
        else { return Ok(()) };
        let Some(p) = rows.first().and_then(|k| self.pr(k)) else { return Ok(()) };
        let (key, n, br) = (p.id.clone(), p.number, format!("pr-{}", p.number));
        // `once`: a panic between the fetch and the switch must not run the
        // switch a second time in the next generation — the host remembers the
        // outcome under this key and replays it instead.
        cx.process()
            .run(cmd("git").args(["fetch", "origin", &format!("pull/{n}/head:{br}")]).cwd(&wt))
            .once(Once::Fetch(key.clone())).timeout(ms(60_000))
            .then(move |_, cx, out| {
                out?.check()?;
                cx.process().run(cmd("git").args(["switch", &br]).cwd(&wt))
                    .once(Once::Switch(key)).timeout(ms(30_000))
                    .then(|_, _cx, out| { out?.check()?; Ok(()) });
                Ok(())
            });
        Ok(())
    }

    fn online(&mut self) { self.offline_since = None; self.rate_limited_until = None; self.net_backoff.reset(); }
    fn pr(&self, key: &str) -> Option<&Pr> { self.prs.iter().find(|p| p.id == key) }
}

/// The device-flow poll waits minutes, and that is what a job is for: the
/// interval is the server's to dictate, `slow_down` widens it, and none of that
/// should become a timer state machine in `update` (req. 1).
#[molf::job]
fn poll_token(cx: &JobCx, f: Flow) -> Result<String> {
    let mut wait = ms(f.interval * 1000);
    // Bounded by the server's own two numbers, so the loop needs no clock.
    for _ in 0..(f.expires_in / f.interval).max(1) {
        cx.sleep(wait);
        let r: TokenReply = cx.http().post(format!("https://{}/login/oauth/access_token", f.host))
            .json(&json!({ "client_id": CLIENT_ID, "device_code": f.device_code,
                           "grant_type": "urn:ietf:params:oauth:grant-type:device_code" }))?
            .timeout(ms(10_000)).send()?.json()?;
        match (r.access_token, r.error.as_deref()) {
            (Some(t), _) => return Ok(t),
            (_, Some("authorization_pending")) => {}
            (_, Some("slow_down")) => wait = wait + ms(5_000), // the server's own remedy
            (_, e) => return Err(Error::invalid(e.unwrap_or("device flow refused"))),
        }
    }
    Err(Error::invalid("device code expired"))
}

/// One conditional request, then — only if it changed — one walk over the
/// cursors, with the rate-limit headers read on the way out. The panel stays
/// alive throughout, in a second instance.
#[molf::job]
fn fetch_prs(cx: &JobCx, q: Query) -> Result<Fetched> {
    let token = cx.secret(TOKEN)?;
    // The ETag lives here and only here. GitHub's GraphQL endpoint is a POST and
    // answers 304 to nobody, so a conditional request there is a header that
    // does nothing; this one-row REST search does honour it, and a 304 costs
    // neither a page walk nor a rate-limit unit (req. 2). It is deliberately
    // wider than the two searches below — anything that involves me — so the
    // guard is conservative: an extra fetch now and then, never a missed change.
    let mut guard = cx.http().get(guard_url(&q)).bearer(&token).timeout(ms(15_000)).retry(3);
    // Only when there is one: an empty `if-none-match` asks nothing.
    if let Some(tag) = &q.etag { guard = guard.header("if-none-match", tag); }
    let res = guard.send()?;
    if let Some(until) = limited(cx, &res) { return Ok(Fetched::Limited(until)) }
    if res.status() == 304 { return Ok(Fetched::Unchanged) }
    let etag = res.header("etag");
    res.error_for_status()?;

    // Two searches in one document: which bucket a pull request arrived in *is*
    // the answer to «mine or waiting for me», so nothing has to be compared
    // against the viewer, and the two tabs are filters over one list.
    let orgs: String = q.orgs.iter().map(|o| format!(" org:{o}")).collect();
    let (mut after, mut prs) = ([None::<String>, None::<String>], Vec::<Pr>::new());
    loop {
        let res = cx.http().post(format!("https://api.{}/graphql", q.host))
            .bearer(&token)
            .json(&json!({ "query": QUERY, "variables": {
                "mine": format!("is:open is:pr author:@me{orgs}"),
                "review": format!("is:open is:pr review-requested:@me{orgs}"),
                "afterMine": after[0], "afterReview": after[1] } }))?
            .timeout(ms(15_000))
            .retry(3) // exponential with jitter: the guest has no entropy to spread by hand
            .send()?;
        if let Some(until) = limited(cx, &res) { return Ok(Fetched::Limited(until)) }
        let page: Page = res.error_for_status()?.json()?;
        for (i, (bucket, mine)) in [(page.mine, true), (page.review, false)].into_iter().enumerate() {
            let Bucket { nodes, page_info } = bucket;
            for n in nodes { merge(&mut prs, Pr::of(n, mine)); }
            after[i] = page_info.has_next_page.then_some(page_info.end_cursor).flatten();
        }
        if after.iter().all(Option::is_none) { return Ok(Fetched::Fresh { prs, etag }) }
    }
}

/// One pull request is one row. A PR I opened and was also asked to review comes
/// back in both searches; both flags survive, the key does not repeat, and the
/// «All» tab never gets two rows under one id.
fn merge(prs: &mut Vec<Pr>, pr: Pr) {
    match prs.iter_mut().find(|e| e.id == pr.id) {
        Some(e) => { e.mine |= pr.mine; e.review_requested |= pr.review_requested; }
        None => prs.push(pr),
    }
}

/// The request the ETag is for: everything open that involves me, one row, no
/// payload. Its answer is a yes/no about the whole list.
fn guard_url(q: &Query) -> String {
    let orgs: String = q.orgs.iter().map(|o| format!("+org:{o}")).collect();
    format!("https://api.{}/search/issues?per_page=1&q=is:open+is:pr+involves:@me{orgs}", q.host)
}

/// An exhausted limit is not a failure to retry into: it is a date, and the
/// panel says it out loud until it passes. Both forms GitHub sends are read —
/// an absolute reset and a delay in seconds (req. 2).
fn limited(cx: &JobCx, res: &Response) -> Option<Moment> {
    let spent = matches!(res.status(), 403 | 429)
        || res.header("x-ratelimit-remaining").as_deref() == Some("0");
    if !spent { return None }
    res.header("x-ratelimit-reset").and_then(|v| v.parse().ok()).map(Moment::from_unix)
        .or_else(|| res.header("retry-after").and_then(|v| v.parse::<u64>().ok())
            .map(|s| cx.now() + ms(s * 1000)))
}

/// Every REST write in one place. GraphQL answers the list in one round trip,
/// REST owns the verbs, and using both is cheaper than forcing either (req. 2).
#[molf::job]
fn write_pr(cx: &JobCx, w: Write) -> Result<()> {
    let token = cx.secret(TOKEN)?;
    let base = format!("https://api.{}/repos/{}/pulls/{}", w.host, w.repo, w.number);
    let req = match &w.what {
        What::Approve => cx.http().post(format!("{base}/reviews")).json(&json!({"event": "APPROVE"}))?,
        What::Request(b) => cx.http().post(format!("{base}/reviews")).json(&json!({"event": "REQUEST_CHANGES", "body": b}))?,
        What::Merge => cx.http().put(format!("{base}/merge")).json(&json!({"merge_method": "merge"}))?,
    };
    req.bearer(&token).timeout(ms(20_000)).retry(3).send()?.error_for_status()?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Tab { Review, Mine, All }

impl Tab {
    const ALL: [Tab; 3] = [Tab::Review, Tab::Mine, Tab::All];
    fn part(self) -> Part { match self { Self::Review => Part::Review, Self::Mine => Part::Mine, Self::All => Part::All } }
    fn title(self) -> Message { match self { Self::Review => m!(t_review), Self::Mine => m!(t_mine), Self::All => m!(t_all) } }
    /// "All" is the only tab that ignores the window's repository: the other two
    /// answer «what is waiting for me here», and «here» is the context (req. 6).
    fn keeps(self, p: &Pr, repo: Option<&str>) -> bool {
        let here = repo.is_none_or(|r| r == p.repo);
        match self { Self::Review => p.review_requested && here, Self::Mine => p.mine && here, Self::All => true }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Ci { None, Pending, Passing, Failing }

impl Ci {
    /// Four whole strings, chosen here: a status glyph or a suffix built from
    /// the variant name would be untranslatable by construction.
    fn title(self) -> Message {
        match self { Self::None => m!(ci_none), Self::Pending => m!(ci_pending),
                     Self::Passing => m!(ci_passing), Self::Failing => m!(ci_failing) }
    }
    fn tone(self) -> Tone { [Tone::Dim, Tone::Normal, Tone::Success, Tone::Danger][self as usize] }
}

/// One document, two paginated searches. Aliases carry what can be flattened;
/// what cannot — `author { login }`, the check rollup — is why `Node` below is
/// a separate type from `Pr`.
const QUERY: &str = r#"
query($mine: String!, $review: String!, $afterMine: String, $afterReview: String) {
  mine:   search(query: $mine,   type: ISSUE, first: 50, after: $afterMine)   { ...page }
  review: search(query: $review, type: ISSUE, first: 50, after: $afterReview) { ...page } }
fragment page on SearchResultItemConnection {
  pageInfo { hasNextPage endCursor }
  nodes { ... on PullRequest {
    id number title url headRefName updatedAt
    repository { name: nameWithOwner } author { name: login }
    checks: commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
    files(first: 100) { nodes { path additions deletions } } } } }"#;

#[derive(Serialize, Deserialize, Clone)]
struct Pr { id: String, number: u32, title: String, url: String, repo: String, head: String,
            author: String, updated: Moment, mine: bool, review_requested: bool, ci: Ci,
            files: Vec<FileStat> }
#[derive(Serialize, Deserialize, Clone)] struct FileStat { path: String, additions: u32, deletions: u32 }
#[derive(Serialize, Deserialize, Clone)]
struct Flow { host: String, device_code: String, user_code: String, verification_uri: String,
              interval: u64, expires_in: u64 }
#[derive(Deserialize)] struct TokenReply { access_token: Option<String>, error: Option<String> }
#[derive(Serialize, Deserialize)] struct Query { host: String, etag: Option<String>, orgs: Vec<String> }
#[derive(Serialize, Deserialize)]
enum Fetched { Unchanged, Limited(Moment), Fresh { prs: Vec<Pr>, etag: Option<String> } }
#[derive(Deserialize)] struct Page { mine: Bucket, review: Bucket }
#[derive(Deserialize)] struct Bucket { nodes: Vec<Node>, page_info: PageInfo }
#[derive(Deserialize)] struct PageInfo { has_next_page: bool, end_cursor: Option<String> }
#[derive(Deserialize)] struct Named { name: String }
#[derive(Deserialize)] struct Nodes<T> { nodes: Vec<T> }
#[derive(Deserialize)] struct Commit { commit: Rollup }
#[derive(Deserialize)] struct Rollup { status_check_rollup: Option<State> }
#[derive(Deserialize)] struct State { state: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node { id: String, number: u32, title: String, url: String, head_ref_name: String,
              updated_at: Moment, repository: Named, author: Named,
              checks: Nodes<Commit>, files: Nodes<FileStat> }

impl Pr {
    /// The bucket the node came in decides both flags, so nothing is inferred;
    /// a node that comes in both is merged, not duplicated (see `merge`).
    fn of(n: Node, mine: bool) -> Pr {
        let rollup = n.checks.nodes.first().and_then(|c| c.commit.status_check_rollup.as_ref());
        Pr { id: n.id, number: n.number, title: n.title, url: n.url, repo: n.repository.name,
             head: n.head_ref_name, author: n.author.name, updated: n.updated_at,
             mine, review_requested: !mine, files: n.files.nodes,
             ci: match rollup.map(|s| s.state.as_str()) {
                 Some("SUCCESS") => Ci::Passing,
                 Some("FAILURE" | "ERROR") => Ci::Failing,
                 Some(_) => Ci::Pending,
                 None => Ci::None,
             } }
    }
}
#[derive(Serialize, Deserialize)] struct Write { host: String, repo: String, number: u32, what: What }
#[derive(Serialize, Deserialize)] enum What { Approve, Request(String), Merge }
