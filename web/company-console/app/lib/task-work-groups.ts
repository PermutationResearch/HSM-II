export type WorkGroupTask = {
  id: string;
  title: string;
  state: string;
  project_id?: string | null;
  workspace_attachment_paths?: unknown;
};

export type SuggestedWorkGroup = {
  key: string;
  basis: string;
  tasks: WorkGroupTask[];
};

function attachments(task: WorkGroupTask): string[] {
  return Array.isArray(task.workspace_attachment_paths)
    ? task.workspace_attachment_paths.filter((path): path is string => typeof path === "string" && path.trim().length > 0)
      .map((path) => path.trim())
    : [];
}

/** Read-only grouping from explicit task relationships; it does not imply dependencies or dispatch order. */
export function suggestWorkGroups(tasks: WorkGroupTask[]): SuggestedWorkGroup[] {
  const buckets = new Map<string, { basis: string; tasks: WorkGroupTask[] }>();
  for (const task of tasks) {
    if (/done|complete|closed/i.test(task.state)) continue;
    const projectId = task.project_id?.trim();
    const keys = [
      ...(projectId ? [[`project:${projectId}`, `Shared project ${projectId}`]] : []),
      ...attachments(task).map((path) => [`attachment:${path}`, `Shared attachment ${path}`]),
    ];
    const seen = new Set<string>();
    for (const [key, basis] of keys) {
      if (seen.has(key)) continue;
      seen.add(key);
      if (!buckets.has(key)) buckets.set(key, { basis, tasks: [] });
      buckets.get(key)!.tasks.push(task);
    }
  }
  return [...buckets.entries()]
    .filter(([, group]) => group.tasks.length >= 2)
    .map(([key, group]) => ({ key, basis: group.basis, tasks: group.tasks.sort((a, b) => a.title.localeCompare(b.title)) }))
    .sort((a, b) => b.tasks.length - a.tasks.length || a.key.localeCompare(b.key))
    .slice(0, 4);
}
