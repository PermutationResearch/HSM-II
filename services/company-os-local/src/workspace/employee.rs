//! A procedure is an ordered list of data transformations. Only the operator
//! chooses capabilities. Model output and browser records are plain data.
use super::*;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Employee {
    role: String,
    procedure: String,
    steps: Vec<Step>,
    #[serde(default)]
    filter: String,
    #[serde(default)]
    source_url: String,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Step {
    Clean,
    Tally,
    Review,
    Filter,
    Draft,
    Check,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Job {
    employee: Employee,
    draft: Draft,
    cursor: usize,
}

impl Job {
    fn key(&self) -> Result<String> {
        Ok(hash(serde_json::to_vec(self)?))
    }
    fn start(r: &Request, instruction: &str) -> Result<Self> {
        let employee = r.employee.clone().context("Select an employee")?;
        ensure!(
            !r.title.trim().is_empty()
                && !r.owner.trim().is_empty()
                && !employee.role.trim().is_empty()
                && employee.role.len() <= 200
                && employee.procedure.len() <= 4000
                && (1..=6).contains(&employee.steps.len()),
            "Give this employee a role and one to six steps"
        );
        let source = if r.source.trim().is_empty() {
            r.brief.clone()
        } else {
            r.source.clone()
        };
        ensure!(
            !source.trim().is_empty() && !source.contains('\0'),
            "Enter a brief or source records"
        );
        let mut evidence = vec![format!("{} · {}", r.owner, employee.role)];
        if !employee.source_url.is_empty() {
            evidence.push(format!("Website · {}", employee.source_url));
        }
        let draft = Draft {
            words: crate::sandbox::word_count(&source)?,
            output: source.clone(),
            source,
            mode: "employee".into(),
            removed: 0,
            model: String::new(),
            context: r.context(),
            workflow: r.workflow.clone(),
            instruction: instruction.into(),
            evidence,
        };
        Ok(Self {
            employee,
            draft,
            cursor: 0,
        })
    }
    fn prompt(&self, r: &Request) -> Result<Value> {
        let action=match self.employee.steps.get(self.cursor){
            Some(Step::Draft)=>"Produce the requested deliverable. Follow the employee procedure and assignment.",
            Some(Step::Check)=>"Review the work against the original evidence and task. List factual discrepancies, missing details and proposed corrections. Do not approve anything.",
            _=>bail!("No model step pending"),
        };
        let mut prompt = json!({"employee":r.owner,"role":self.employee.role,"procedure":self.employee.procedure,
            "task":r.title,"brief":r.brief,"goal":r.goal,"workflow":r.workflow,"standingInstruction":self.draft.instruction,
            "ownerApproval":r.approval,"action":action,"work":self.draft.output});
        if matches!(self.employee.steps[self.cursor], Step::Check) {
            prompt["original"] = json!(self.draft.source);
        }
        ensure!(
            prompt.to_string().len() <= 8000,
            "Shorten the records or brief before using a model"
        );
        Ok(prompt)
    }
    fn accept(&mut self, r: &Request) -> Result<()> {
        ensure!(
            !r.output.trim().is_empty() && !r.model.trim().is_empty(),
            "Model did not return a deliverable"
        );
        let name = match self.employee.steps.get(self.cursor) {
            Some(Step::Draft) => {
                self.draft.output = r.output.clone();
                "Draft"
            }
            Some(Step::Check) => {
                self.draft
                    .output
                    .push_str(&format!("\n\nReview notes\n{}", r.output));
                "Check"
            }
            _ => bail!("Unexpected model result"),
        };
        self.draft.model = r.model.clone();
        self.draft.evidence.push(format!("{name} · {}", r.model));
        self.cursor += 1;
        Ok(())
    }
    fn advance(&mut self, r: &Request) -> Result<()> {
        while let Some(step) = self.employee.steps.get(self.cursor) {
            let input = &self.draft.output;
            let (operation, output) = match step {
                Step::Clean => ("Remove duplicate lines", deduplicate(input).0),
                Step::Review => (
                    "Build checklist",
                    r.checklist(input, &self.draft.instruction),
                ),
                Step::Tally => ("Count matches in Linux VM", crate::vm::tally(input)?),
                Step::Filter => {
                    let term = self.employee.filter.trim().to_lowercase();
                    ensure!(!term.is_empty(), "Choose text to match");
                    let rows = input
                        .lines()
                        .filter(|l| l.to_lowercase().contains(&term))
                        .collect::<Vec<_>>();
                    ensure!(!rows.is_empty(), "No records matched the filter");
                    ("Filter records", rows.join("\n"))
                }
                Step::Draft | Step::Check => break,
            };
            self.draft.evidence.push(format!(
                "{operation} · {} lines → {}",
                input.lines().count(),
                output.lines().count()
            ));
            self.draft.output = output;
            self.cursor += 1;
        }
        ensure!(
            self.draft.output.len() <= 65536,
            "Split the assignment into smaller parts"
        );
        Ok(())
    }
}

pub(super) fn progress(company: &Company, r: &Request) -> Result<Value> {
    if let Some(job) = company.jobs.get(&r.task) {
        return Ok(
            json!({"stage":"pending","revision":job.key()?,"completed":job.cursor,"total":job.employee.steps.len(),
            "employee":job.employee, "source":job.draft.source,"current":job.draft.output,"instruction":job.draft.instruction,"evidence":job.draft.evidence,"next":job.employee.steps[job.cursor]}),
        );
    }
    let state = view(company, r)?;
    Ok(
        json!({"stage":state["stage"],"revision":state["revision"],"instruction":state["instruction"]}),
    )
}

pub(super) fn handle(company: &mut Company, r: &Request) -> Result<Value> {
    let instruction = company
        .instructions
        .get(&r.workflow)
        .map_or("", String::as_str);
    let mut job = if r.op == "assign" {
        ensure!(
            !company.jobs.contains_key(&r.task) && !company.tasks.contains_key(&r.task),
            "This task already has local work"
        );
        Job::start(r, instruction)?
    } else {
        let mut job = company.jobs.remove(&r.task).context("No pending work")?;
        ensure!(
            job.key()? == r.revision,
            "Work changed. Reopen the assignment."
        );
        if r.op == "cancelJob" {
            return progress(company, r);
        }
        ensure!(
            job.draft.context == r.context() && job.draft.instruction == instruction,
            "Task or instructions changed. Cancel and assign again."
        );
        if r.op == "resumeJob" {
            return Ok(json!({"revision":job.key()?,"prompt":job.prompt(r)?}));
        }
        ensure!(r.op == "modelResult", "Unknown action");
        job.accept(r)?;
        job
    };
    job.advance(r)?;
    if job.cursor == job.employee.steps.len() {
        company
            .tasks
            .insert(r.task.clone(), r.checkpoint(&job.draft)?);
        return progress(company, r);
    }
    let prompt = job.prompt(r)?;
    let revision = job.key()?;
    company.jobs.insert(r.task.clone(), job);
    Ok(json!({"stage":"pending","revision":revision,"prompt":prompt}))
}
