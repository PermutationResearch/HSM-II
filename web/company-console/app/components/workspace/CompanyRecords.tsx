import Link from "next/link";
import { readJsonObject } from "@/app/lib/hsm-query-utils";
import { isJsonNumber, isJsonObject, isJsonString, type JsonValue } from "@/app/lib/json-value";

function text(value: JsonValue) {
  return isJsonString(value) ? value : "";
}

function rows(value: JsonValue) {
  if (!Array.isArray(value) || !value.every(isJsonObject)) {
    throw new Error("Linked records are incomplete.");
  }
  return value;
}

export async function loadCompanyRecords(companyId: string, query: string, signal: AbortSignal) {
  const params = new URLSearchParams({ q: query });
  const response = await fetch(
    `/api/company/companies/${encodeURIComponent(companyId)}/schema-catalog/ask?${params}`,
    { credentials: "same-origin", cache: "no-store", signal },
  );
  if (response.status === 401 || response.status === 403) {
    throw new Error("You need an active company membership to access linked records.");
  }
  if (!response.ok) throw new Error(`Linked records are unavailable (${response.status}).`);
  const data = await readJsonObject(response);
  if (data.company_id !== companyId)
    throw new Error("Could not verify the company for these records.");
  if (!isJsonNumber(data.per_relation_limit)) throw new Error("Linked records are incomplete.");
  const decisionsVisible = data.can_read_decisions === true;
  const sources = rows(data.sources ?? []).map((source) => {
    const { kind, id, title, quote, updated_at, task_id, revision, sha256 } = source;
    if (
      (kind !== "document" && kind !== "memory") ||
      !isJsonString(id) ||
      !id.trim() ||
      !isJsonString(quote) ||
      !quote.trim() ||
      !isJsonString(updated_at) ||
      !Number.isFinite(Date.parse(updated_at)) ||
      (revision !== null && !isJsonNumber(revision))
    ) {
      throw new Error("The source for a quoted record is incomplete.");
    }
    return {
      kind,
      id,
      title: text(title) || "Untitled",
      quote,
      updatedAt: updated_at,
      taskId: text(task_id),
      revision,
      sha256: text(sha256),
    };
  });
  const records = rows(data.records).map(({ task, entities, documents, decisions }) => {
    if (!isJsonObject(task) || !text(task.id) || !text(task.title) || !isJsonObject(entities)) {
      throw new Error("Linked task details are incomplete.");
    }
    return {
      id: text(task.id),
      title: text(task.title),
      state: text(task.state),
      project: text(entities.project),
      projectId: text(entities.project_id),
      goal: text(entities.goal),
      documents: rows(documents),
      decisions: (decisionsVisible ? rows(decisions) : []).map((decision) => ({
        id: text(decision.id),
        question: text(decision.question),
        dri: text(decision.dri),
        digest: text(decision.digest),
        events: rows(decision.events).map(({ kind, digest, body }) => {
          const event = isJsonObject(body) ? body : {};
          return {
            digest: text(digest),
            description:
              kind === "outcome_observed"
                ? `Outcome · ${text(event.summary)}`
                : kind === "human_intervention_recorded"
                  ? `Intervention · ${text(event.rationale)}`
                  : `Decision · ${text(event.option_key)} by ${text(event.decided_by)}`,
          };
        }),
      })),
    };
  });
  return {
    records,
    sources,
    decisionsVisible,
    limit: data.per_relation_limit,
  };
}

export type CompanyRecordResults = Awaited<ReturnType<typeof loadCompanyRecords>>;

function SourceQuotes({ sources }: Pick<CompanyRecordResults, "sources">) {
  return (
    <section className="space-y-2" aria-labelledby="source-quotes">
      <h3 id="source-quotes" className="font-medium">
        Source excerpts ({sources.length})
      </h3>
      <p className="text-xs text-muted-foreground">
        These are untrusted records. Verify the source before acting on an excerpt.
      </p>
      {sources.map(({ kind, id, title, quote, updatedAt, taskId, revision, sha256 }) => (
        <figure
          key={`${kind}:${id}`}
          className="space-y-2 rounded-xl border border-admin-border bg-card p-4 [overflow-wrap:anywhere]"
        >
          <figcaption className="space-y-1">
            <p className="font-medium">
              {kind === "memory" ? "Memory" : "Document"} ·{" "}
              <cite className="not-italic">{title}</cite>
            </p>
            <p className="text-xs text-muted-foreground">
              <code>{id}</code>
              {revision !== null && ` · revision ${revision}`} · Updated{" "}
              <time dateTime={updatedAt}>{new Date(updatedAt).toLocaleString()}</time>
            </p>
          </figcaption>
          <blockquote
            dir="auto"
            className="whitespace-pre-wrap border-s-2 border-admin-border ps-3 leading-relaxed"
          >
            {quote}
          </blockquote>
          {sha256 && (
            <p className="text-xs text-muted-foreground">
              SHA-256 <code>{sha256}</code>
            </p>
          )}
          {taskId && (
            <Link
              href={`/workspace/issues?focus=${encodeURIComponent(taskId)}`}
              className="inline-block text-xs text-primary underline underline-offset-4"
            >
              Open task {taskId}
            </Link>
          )}
        </figure>
      ))}
    </section>
  );
}

export function CompanyRecords({ data }: { data: CompanyRecordResults }) {
  const { records, sources, decisionsVisible, limit } = data;
  return (
    <section className="space-y-2 text-sm" aria-labelledby="linked-records">
      <h2 id="linked-records" className="font-semibold">
        Company records
      </h2>
      {sources.length > 0 && <SourceQuotes sources={sources} />}
      {records.length > 0 && (
        <p className="text-xs text-muted-foreground">
          Top matching tasks with up to {limit} documents per task.{" "}
          {decisionsVisible
            ? `Includes up to ${limit} decisions per task and ${limit} events per decision.`
            : "Decisions are restricted for your role."}
        </p>
      )}
      {!records.length && !sources.length && <p>No linked tasks or sources matched this search.</p>}
      {records.map(({ id, title, state, project, projectId, goal, documents, decisions }) => (
        <article
          key={id}
          className="space-y-2 break-words rounded-xl border border-admin-border bg-card p-4"
        >
          <h3 className="font-medium">
            <Link
              className="text-primary underline underline-offset-4"
              href={`/workspace/issues?focus=${encodeURIComponent(id)}`}
            >
              {title}
            </Link>
            <span className="ml-2 text-xs text-muted-foreground">{state}</span>
          </h3>
          <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
            {project && (
              <span>
                Project ·{" "}
                {projectId ? (
                  <Link
                    className="underline"
                    href={`/workspace/issues?project=${encodeURIComponent(projectId)}`}
                  >
                    {project}
                  </Link>
                ) : (
                  project
                )}
              </span>
            )}
            {goal && <span>Goal · {goal}</span>}
          </div>
          {documents.map((doc) => (
            <details className="text-xs" key={text(doc.id)}>
              <summary className="cursor-pointer">
                Document · {text(doc.title) || text(doc.source)} · revision {String(doc.revision)}
              </summary>
              <p className="mt-1 break-all text-muted-foreground">
                {text(doc.source)} · SHA-256 <code>{text(doc.sha256)}</code>
              </p>
            </details>
          ))}
          {decisions.map((decision) => (
            <details key={decision.id} className="border-t border-admin-border pt-2">
              <summary className="cursor-pointer">
                Decision · {decision.question || decision.id}
              </summary>
              <div className="mt-2 space-y-1 text-xs">
                <p>Responsible · {decision.dri}</p>
                {decision.events.map((event) => (
                  <p key={event.digest}>{event.description}</p>
                ))}
                <p className="break-all text-muted-foreground">
                  Decision digest <code>{decision.digest}</code>
                </p>
              </div>
            </details>
          ))}
        </article>
      ))}
    </section>
  );
}
