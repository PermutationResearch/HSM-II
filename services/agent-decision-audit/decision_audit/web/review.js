"use strict";
(() => {
  const data = JSON.parse(document.getElementById("audit-packet").textContent);
  const packet = data.packet;
  const selected = new Set();
  const decisions = new Map();
  const recordPositions = new Map(packet.records.map((record, index) => [record.id, index]));
  const $ = (id) => document.getElementById(id);
  function element(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }
  function field(label, control) {
    const wrapper = element("label", "field", label);
    wrapper.append(control);
    return wrapper;
  }
  function evidenceLinks(ids) {
    const links = element("div", "evidence-links");
    for (const id of ids) {
      const index = recordPositions.get(id);
      const button = element(
        "button",
        "evidence-link",
        `Record ${String(index + 1).padStart(2, "0")}`,
      );
      button.type = "button";
      button.addEventListener("click", () => {
        const record = $(`record-${index}`);
        record.open = true;
        record.scrollIntoView({ block: "start" });
        record.querySelector("summary").focus({ preventScroll: true });
      });
      links.append(button);
    }
    return links;
  }
  for (const [target, title, count] of [
    ["findings", "Decision findings", packet.findings.length],
    ["controls", "Positive controls", (packet.positive_controls || []).length],
    ["records", "Evidence records", packet.records.length],
    ["review", "Save review", null],
  ]) {
    const link = element("a", "", title);
    link.href = `#${target}`;
    if (count !== null) link.append(element("span", "", String(count).padStart(2, "0")));
    $("navigation").append(link);
  }
  const coverage = packet.coverage || {};
  $("coverage").textContent =
    `${packet.records.length} evidence records selected from ${coverage.events ?? "an unknown number of"} events. ${coverage.tool_calls ?? "Unknown"} tool calls in the source session.`;
  $("finding-count").textContent = `${packet.findings.length} awaiting review`;
  $("record-count").textContent = `${packet.records.length} records`;
  $("packet-digest").textContent = `Packet ${data.packet_sha256.slice(0, 16)}`;
  if (packet.synthetic === true) {
    $("synthetic-note").hidden = false;
    $("case-label").textContent = "SYNTHETIC DEMONSTRATION";
    $("download-review").textContent = "Download synthetic review";
  }
  packet.findings.forEach((finding, index) => {
    const section = element("article", "finding");
    section.id = `finding-${index}`;
    section.append(
      element(
        "span",
        `badge ${finding.status === "hypothesis" ? "hypothesis" : ""}`,
        finding.status || "candidate",
      ),
    );
    section.append(element("h3", "", finding.title));
    section.append(
      element("p", "observed", finding.observed || "No observation summary supplied."),
    );
    if (finding.limitations) section.append(element("p", "limit", finding.limitations));
    section.append(evidenceLinks(finding.evidence_ids));
    const fields = element("div", "decision-fields");
    const status = element("select");
    for (const [value, label] of [
      ["needs_review", "Not yet reviewed"],
      ["confirmed", "Confirm finding"],
      ["dismissed", "Dismiss finding"],
      ["insufficient_evidence", "Insufficient evidence"],
    ]) {
      const option = element("option", "", label);
      option.value = value;
      status.append(option);
    }
    status.setAttribute("aria-label", `Decision for finding ${index + 1}`);
    const reason = element("textarea");
    reason.placeholder = "What supports your decision, or what context is missing?";
    reason.setAttribute("aria-label", `Reason for finding ${index + 1}`);
    const expected = element("textarea");
    expected.value = finding.proposed_regression || "";
    expected.setAttribute("aria-label", `Expected behavior for finding ${index + 1}`);
    fields.append(
      field("Your decision", status),
      field("Reason for this decision", reason),
      field("Expected behavior if confirmed", expected),
    );
    section.append(fields);
    decisions.set(finding.id, { status, reason, expected });
    $("finding-list").append(section);
  });
  for (const control of packet.positive_controls || []) {
    const row = element("article", "control");
    row.append(element("h3", "", control.title), evidenceLinks(control.evidence_ids));
    $("control-list").append(row);
  }
  if (!(packet.positive_controls || []).length)
    $("control-list").append(
      element("p", "muted", "No positive controls supplied in this packet."),
    );
  packet.records.forEach((record, index) => {
    const details = element("details", "record");
    details.id = `record-${index}`;
    const summary = element("summary");
    summary.append(
      element("span", "record-number", String(index + 1).padStart(2, "0")),
      element(
        "span",
        "record-title",
        `${record.tool_name || record.kind || "Record"} · ${record.timestamp || "Time unavailable"}`,
      ),
      element("span", "record-role", record.role || "unknown"),
    );
    const content = element("pre", "", record.content);
    const checkbox = element("input");
    checkbox.type = "checkbox";
    checkbox.setAttribute("aria-label", `Include reviewed record ${index + 1}`);
    checkbox.addEventListener("change", () => {
      if (checkbox.checked) selected.add(record.id);
      else selected.delete(record.id);
      $("selection-count").textContent =
        `${selected.size} of ${packet.records.length} records selected`;
    });
    const label = element("label", "check");
    label.append(checkbox, element("span", "", "Include this reviewed record"));
    details.append(
      summary,
      content,
      element("p", "metadata", `${record.id} · ${data.record_hashes[record.id].slice(0, 16)}`),
      label,
    );
    $("record-list").append(details);
  });
  $("download-review").addEventListener("click", () => {
    const reviewer = $("reviewer").value.trim();
    const approved = $("evaluation-approval").checked;
    const read = $("read-confirmation").checked;
    function error(message, target) {
      $("feedback").className = "feedback error";
      $("feedback").textContent = message;
      target.focus();
    }
    if (!reviewer) return error("Enter your reviewer name before saving.", $("reviewer"));
    const rows = [];
    for (const finding of packet.findings) {
      const fields = decisions.get(finding.id);
      const row = {
        finding_id: finding.id,
        status: fields.status.value,
        reason: fields.reason.value.trim(),
        expected_behavior: fields.expected.value.trim(),
      };
      if (row.status !== "needs_review" && !row.reason)
        return error("Add a reason for each reviewed finding.", fields.reason);
      if (row.status === "confirmed" && !row.expected_behavior)
        return error("Describe the expected behavior for a confirmed finding.", fields.expected);
      rows.push(row);
    }
    if (approved && selected.size === 0)
      return error(
        "Select at least one reviewed evidence record before allowing evaluation.",
        $("evaluation-approval"),
      );
    if (approved && !read)
      return error(
        "Confirm that you reviewed the selected records before allowing evaluation.",
        $("read-confirmation"),
      );
    const ids = packet.records
      .filter((record) => selected.has(record.id))
      .map((record) => record.id);
    const review = {
      schema: "decision-audit.candidate-decisions.v1",
      packet_sha256: data.packet_sha256,
      synthetic: packet.synthetic === true,
      reviewer,
      recorded_at: new Date().toISOString(),
      decisions: rows,
      evaluation_authorization: {
        approved,
        selected_event_ids: ids,
        content_sha256s: Object.fromEntries(ids.map((id) => [id, data.record_hashes[id]])),
        destination: "local_ollama",
        permitted_uses: approved ? ["evaluation"] : [],
        manual_review_confirmed: approved && read,
      },
    };
    const text = JSON.stringify(review, null, 2) + "\n";
    $("review-json").textContent = text;
    const url = URL.createObjectURL(new Blob([text], { type: "application/json" }));
    const link = element("a");
    link.href = url;
    link.download = `decision-audit-${packet.synthetic ? "synthetic-" : ""}review-${Date.now()}.json`;
    document.body.append(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    $("feedback").className = "feedback success";
    $("feedback").textContent = approved
      ? `Review file prepared for ${ids.length} selected records. No evaluation has started.`
      : "Review file prepared. No evaluation permission was granted.";
  });
})();
