use std::collections::HashMap;
use std::sync::Mutex;

pub(super) struct Request {
    pub sequence: u64,
    pub jobs: Vec<String>,
    pub force: bool,
}

impl Request {
    pub(super) fn submit(
        self,
        feedback: &Feedback,
        mut request: impl FnMut(&str, bool) -> Result<(), String>,
    ) {
        for job in self.jobs {
            report(feedback, &job, self.sequence, request(&job, self.force));
        }
    }
}

#[derive(Default)]
pub(super) struct Feedback(Mutex<HashMap<String, (u64, Option<String>)>>);

impl Feedback {
    pub(super) fn rejection(&self, job: &str) -> Option<String> {
        self.0.lock().ok()?.get(job)?.1.clone()
    }
}

pub(super) fn report(feedback: &Feedback, job: &str, sequence: u64, result: Result<(), String>) {
    if let Err(error) = &result {
        tracing::warn!(%job, %error, "Backup request rejected");
    }
    if let Ok(mut reports) = feedback.0.lock()
        && reports.get(job).is_none_or(|(prior, _)| sequence >= *prior)
    {
        reports.insert(job.to_owned(), (sequence, result.err()));
    }
}
