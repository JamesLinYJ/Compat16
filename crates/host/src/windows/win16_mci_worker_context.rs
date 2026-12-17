//! Constructor for the native worker's owned call context.

use super::{MciNativeContext, WorkerThreadState};

impl MciNativeContext {
    pub(super) fn new(state: std::rc::Rc<WorkerThreadState>) -> Self {
        Self { state }
    }
}
