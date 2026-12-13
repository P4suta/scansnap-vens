#[cfg(kani)]
mod lifecycle;
#[cfg(kani)]
mod proofs;

use super::{Bridge, Effect, Input, Moment, Request, Response, Side, Unavailable, Uuid};
use crate::settings::{Requested, accept};

const NOW: Moment = Moment::from_millis(0);

#[derive(Clone, Copy)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
enum Action {
    Feed,
    Next,
    Success,
    Failure,
}

#[derive(Clone, Default)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
struct Model {
    first: Option<u8>,
    second: Option<u8>,
    assigned: Option<u8>,
    waiting: bool,
    writing: bool,
    completed: u32,
    lost: u32,
}

impl Model {
    fn feed(&mut self, page: u8) -> Option<u8> {
        if self.lost > 0 {
            self.lost = self.lost.saturating_add(1);
            return None;
        }
        if self.waiting {
            self.waiting = false;
            self.assigned = Some(page);
            self.writing = true;
            return Some(page);
        }
        if self.first.is_none() {
            self.first = Some(page);
        } else if self.second.is_none() {
            self.second = Some(page);
        } else {
            self.lost = self.lost.saturating_add(1);
        }
        None
    }

    fn next(&mut self) -> Option<u8> {
        if self.writing {
            return None;
        }
        if self.assigned.is_none() {
            self.assigned = self.first;
            self.first = self.second.take();
        }
        self.waiting = self.assigned.is_none();
        self.writing = !self.waiting;
        self.assigned
    }

    fn pending(&self) -> u32 {
        u32::from(self.assigned.is_some())
            .saturating_add(u32::from(self.first.is_some()))
            .saturating_add(u32::from(self.second.is_some()))
    }
}

#[derive(Clone)]
struct Run {
    bridge: Bridge<(), u8, 2>,
    id: Uuid,
    model: Model,
    duplex: bool,
    fed: u8,
}

fn request(request: Request) -> Input<(), u8> {
    Input::Request {
        responder: (),
        request,
    }
}

impl Run {
    fn reserved(duplex: bool) -> Option<Self> {
        let settings = accept(&Requested {
            duplex: duplex.then_some("1"),
            ..Requested::default()
        });
        let bridge = Bridge::new(Uuid::from_bytes([0; 16]), [1; 16]);
        let (bridge, _) = bridge.handle(request(Request::CreateJob(settings)), NOW);
        let (bridge, effects) = bridge.handle(Input::Reserved, NOW);
        let [
            Some(Effect::Reply {
                response: Response::Created(path),
                ..
            }),
            None,
        ] = effects.0
        else {
            return None;
        };
        Some(Self {
            bridge,
            id: path.job(),
            model: Model::default(),
            duplex,
            fed: 0,
        })
    }

    fn accepts(&self, action: Action) -> bool {
        self.model.writing || matches!(action, Action::Feed | Action::Next)
    }

    fn step(mut self, action: Action) -> Self {
        if matches!(action, Action::Feed) {
            self.fed = self.fed.saturating_add(1);
        }
        let page = self.fed;
        let side = if page.is_multiple_of(2) {
            Side::Back
        } else {
            Side::Front
        };
        self.apply(action, side, page)
    }

    fn apply(mut self, action: Action, side: Side, page: u8) -> Self {
        let model = &mut self.model;
        let id = self.id;
        let refusal = match action {
            Action::Next if model.writing => Some(Unavailable::JobInProgress),
            Action::Next if model.waiting => Some(Unavailable::Superseded),
            Action::Feed | Action::Next | Action::Success | Action::Failure => None,
        };
        let ((bridge, effects), expected) = match action {
            Action::Feed => {
                let wanted = self.duplex || side == Side::Front;
                let transfer = if wanted { model.feed(page) } else { None };
                (
                    self.bridge.handle(Input::Page { side, page }, NOW),
                    transfer,
                )
            }
            Action::Next => (
                self.bridge.handle(request(Request::NextDocument(id)), NOW),
                model.next(),
            ),
            Action::Success | Action::Failure => {
                model.writing = false;
                if matches!(action, Action::Success) {
                    model.assigned = None;
                    model.completed = model.completed.saturating_add(1);
                }
                let returned = model.assigned;
                (
                    self.bridge.handle(Input::PageWritten { id, returned }, NOW),
                    None,
                )
            }
        };
        if let Some(page) = expected {
            assert!(
                matches!(effects.0, [Some(Effect::Transfer { id: job, page: actual, .. }), None]
                if job == id && actual == page)
            );
        } else if let Some(reason) = refusal {
            assert!(matches!(effects.0, [Some(Effect::Reply {
                response: Response::Unavailable(actual), ..
            }), None] if actual == reason));
        } else {
            assert!(matches!(effects.0, [None, None]));
        }
        let status = bridge.status(NOW);
        assert!(
            status
                .job
                .is_some_and(|info| info.images_completed == model.completed
                    && info.images_to_transfer == model.pending())
        );
        Self { bridge, ..self }
    }
}

#[cfg(test)]
fn explore(run: &Run, remaining: u8) -> u32 {
    let Some(depth) = remaining.checked_sub(1) else {
        return 1;
    };
    let mut paths = 0_u32;
    for action in [Action::Feed, Action::Next, Action::Success, Action::Failure] {
        if run.accepts(action) {
            let next = run.clone().step(action);
            paths = paths.saturating_add(explore(&next, depth));
        }
    }
    paths
}

#[test]
#[ignore = "Exhaustive transfer exploration runs in verify-local"]
fn explore_transfers() {
    const OPERATIONS: u8 = 12;
    const SIMPLEX_PATHS: u32 = 177_382;
    const DUPLEX_PATHS: u32 = 210_472;
    for (duplex, paths) in [(false, SIMPLEX_PATHS), (true, DUPLEX_PATHS)] {
        assert_eq!(
            Run::reserved(duplex).map(|start| explore(&start, OPERATIONS)),
            Some(paths)
        );
    }
}
