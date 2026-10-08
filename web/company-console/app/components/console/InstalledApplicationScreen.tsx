"use client";
import { type FormEventHandler } from "react";
import { type ApplicationView, type ApplicationScreen } from "@/app/lib/application-view";

export function InstalledApplicationScreen({view,screen,busy,onSubmit}: {
  view: ApplicationView; screen: ApplicationScreen; busy: boolean; onSubmit: FormEventHandler<HTMLFormElement>;
}) {
  return <section key={screen.id} className="space-y-3 rounded border p-4">
      <h2 className="text-xl font-medium">{screen.title}</h2>
      {screen.kind === "form" && <form className="flex flex-wrap items-end gap-3" onSubmit={onSubmit}>
        <label>Record ID (leave empty for new)<input className="block rounded border p-2" name="id" /></label>
        {screen.fields.filter(name => name !== "id").map(name => {
          const field = view.models[screen.model].fields[name];
          return <label key={name}>{name}{field.required ? " *" : ""}
            {field.kind === "boolean" ? <select className="block rounded border p-2" name={name} required={field.required}><option value="">Select</option><option value="true">True</option><option value="false">False</option></select>
              : field.kind === "reference" ? <select className="block rounded border p-2" name={name} required={field.required}><option value="">Select record</option>{(view.records[field.references ?? ""] ?? []).map(row => <option key={String(row.id)} value={String(row.id)}>{String(row.name ?? row.id)}</option>)}</select>
              : <input className="block rounded border p-2" name={name} type={field.kind === "number" ? "number" : "text"} step="any" required={field.required} />}
          </label>;
        })}<button className="rounded border px-4 py-2" disabled={busy}>Save</button>
      </form>}
      {screen.kind === "dashboard" ? <p>{(view.records[screen.model] ?? []).length} records</p> : <div className="overflow-x-auto"><table className="w-full text-left"><thead><tr>{["id", ...screen.fields.filter(name => name !== "id")].map(name => <th className="p-2" key={name}>{name}</th>)}</tr></thead><tbody>{(view.records[screen.model] ?? []).map(row => <tr key={String(row.id)}>{["id", ...screen.fields.filter(name => name !== "id")].map(name => <td className="p-2" key={name}>{String(row[name] ?? "")}</td>)}</tr>)}</tbody></table></div>}
    </section>;
}
