#!/usr/bin/env python3
"""Build the Company OS business review from the retained Business Review deck."""

from __future__ import annotations

import argparse
from pathlib import Path

from pptx import Presentation
from pptx.dml.color import RGBColor
from pptx.enum.text import MSO_AUTO_SIZE, PP_ALIGN
from pptx.presentation import Presentation as PresentationType
from pptx.util import Pt


KEPT_REFERENCE_SLIDES = (1, 2, 3, 4, 6, 7, 9, 12, 14)


def delete_unselected_slides(prs: PresentationType) -> None:
    keep = {number - 1 for number in KEPT_REFERENCE_SLIDES}
    slide_ids = prs.slides._sldIdLst  # pylint: disable=protected-access
    for index in range(len(prs.slides) - 1, -1, -1):
        if index not in keep:
            slide_ids.remove(slide_ids[index])


def text_shape(slide, index: int):
    shape = slide.shapes[index]
    if not shape.has_text_frame:
        raise ValueError(f"shape {index} on slide has no text frame")
    return shape


def set_text(shape, text: str, *, size: float | None = None, bold: bool | None = None) -> None:
    frame = shape.text_frame
    frame.clear()
    frame.word_wrap = True
    frame.auto_size = MSO_AUTO_SIZE.NONE
    lines = text.split("\n")
    for index, line in enumerate(lines):
        paragraph = frame.paragraphs[0] if index == 0 else frame.add_paragraph()
        paragraph.text = line
        for run in paragraph.runs:
            if size is not None:
                run.font.size = Pt(size)
            if bold is not None:
                run.font.bold = bold


def set_card(shape, title: str, body: str, *, size: float = 12.0) -> None:
    frame = shape.text_frame
    frame.clear()
    frame.word_wrap = True
    frame.auto_size = MSO_AUTO_SIZE.NONE
    title_p = frame.paragraphs[0]
    title_p.text = title
    title_p.alignment = PP_ALIGN.LEFT
    for run in title_p.runs:
        run.font.bold = True
        run.font.size = Pt(size)
    body_p = frame.add_paragraph()
    body_p.text = body
    body_p.alignment = PP_ALIGN.LEFT
    body_p.space_before = Pt(5)
    for run in body_p.runs:
        run.font.size = Pt(size - 1)


def set_table_cell(
    cell,
    text: str,
    *,
    size: float,
    bold: bool = False,
    color: RGBColor = RGBColor(0x16, 0x22, 0x33),
) -> None:
    cell.text = text
    for paragraph in cell.text_frame.paragraphs:
        for run in paragraph.runs:
            run.font.size = Pt(size)
            run.font.bold = bold
            run.font.color.rgb = color


def set_column_list(shape, title: str, items: list[str], *, size: float = 12.0) -> None:
    frame = shape.text_frame
    frame.clear()
    frame.word_wrap = True
    frame.auto_size = MSO_AUTO_SIZE.NONE
    title_p = frame.paragraphs[0]
    title_p.text = title
    title_p.alignment = PP_ALIGN.LEFT
    for run in title_p.runs:
        run.font.bold = True
        run.font.size = Pt(size + 1)
        run.font.color.rgb = RGBColor(0x35, 0x5B, 0xB9)
    for item in items:
        paragraph = frame.add_paragraph()
        paragraph.text = item
        paragraph.alignment = PP_ALIGN.LEFT
        paragraph.space_before = Pt(4)
        for run in paragraph.runs:
            run.font.size = Pt(size)


def build(reference: Path, output: Path) -> None:
    prs = Presentation(str(reference))
    delete_unselected_slides(prs)
    prs.core_properties.title = "Company OS Business Review"
    prs.core_properties.subject = "Governed autonomous operations strategy review"
    prs.core_properties.author = "Company OS / HSM-II"

    # 1 — title
    slide = prs.slides[0]
    set_text(text_shape(slide, 0), "Company OS\nBusiness Review", size=30, bold=True)
    set_text(
        text_shape(slide, 1),
        "How agents see the operational world, perform durable work, improve with receipts, "
        "and remain governable as autonomy increases.",
        size=14,
    )
    set_text(text_shape(slide, 2), "JULY 29, 2026", size=12, bold=True)
    set_text(text_shape(slide, 3), "COMPANY OS / HSM-II", size=12)

    # 2 — agenda
    slide = prs.slides[1]
    set_text(text_shape(slide, 0), "2", size=9)
    set_text(text_shape(slide, 1), "From product proof to business proof", size=27, bold=True)
    table = next(shape.table for shape in slide.shapes if shape.has_table)
    agenda = [
        ("01", "Executive verdict", "DECIDE"),
        ("02", "The operating loop", "OBSERVED"),
        ("03", "Business panel read", "INFERRED"),
        ("04", "Strategic tensions", "UNKNOWN"),
        ("05", "Proof and gaps", "EVIDENCE"),
        ("06", "90-day decision path", "ACT"),
    ]
    for row, values in enumerate(agenda):
        for column, value in enumerate(values):
            set_table_cell(table.cell(row, column), value, size=12, bold=column != 1)

    # 3 — executive summary
    slide = prs.slides[2]
    set_text(text_shape(slide, 1), "3", size=9)
    set_text(text_shape(slide, 6), "Product control is proven; business value must now be measured", size=25, bold=True)
    set_text(text_shape(slide, 7), "EXECUTIVE SUMMARY", size=10, bold=True)
    set_text(text_shape(slide, 3), "Current status", size=13, bold=True)
    set_text(
        text_shape(slide, 0),
        "Observed: the core execution loop is company-scoped, durable, receipt-bearing, and fail-closed at consequential boundaries.",
        size=12,
    )
    set_text(text_shape(slide, 5), "The single most important insight", size=13, bold=True)
    set_text(
        text_shape(slide, 4),
        "The defensible product is not a smarter agent. It is the governed operating loop that turns agent activity into trustworthy organizational work.",
        size=12,
    )
    set_text(text_shape(slide, 10), "Leadership decision required", size=13, bold=True)
    set_text(
        text_shape(slide, 9),
        "Approve one evidence-first lighthouse workflow with a named DRI, explicit outcome metrics, and bounded autonomy.",
        size=12,
    )
    set_text(text_shape(slide, 11), "ENGINEERING PROVEN", size=10, bold=True)
    status_badge = text_shape(slide, 11)
    status_badge.fill.solid()
    status_badge.fill.fore_color.rgb = RGBColor(0x35, 0x5B, 0xB9)
    for paragraph in status_badge.text_frame.paragraphs:
        for run in paragraph.runs:
            run.font.color.rgb = RGBColor(0xFF, 0xFF, 0xFF)
    set_text(text_shape(slide, 12), "Bottom line", size=12, bold=True)
    set_text(
        text_shape(slide, 13),
        "Do not broaden autonomy faster than the organization can measure trusted completion, human intervention, recovery, and business outcomes.",
        size=12,
    )

    # 4 — four-part operating loop
    slide = prs.slides[3]
    set_text(text_shape(slide, 0), "4", size=9)
    set_text(text_shape(slide, 1), "The operating loop is the product", size=27, bold=True)
    set_text(
        text_shape(slide, 8),
        "Each layer strengthens the next: better context improves execution; durable execution creates receipts; receipts enable learning; governance lets autonomy expand safely.",
        size=12,
    )
    set_text(text_shape(slide, 9), "FOUR LINKED CAPABILITIES", size=10, bold=True)
    cards = [
        (10, 4, "1. See the operational world", "Company, goal, task, DRI, memory, policy and capability state arrive through company-scoped context."),
        (12, 11, "2. Perform durable work", "Tasks, leases, runs, effects and settlement survive chat boundaries and process failure."),
        (14, 13, "3. Improve with receipts", "Typed traces, outcomes and mapping receipts support evaluation without silently changing production."),
        (16, 15, "4. Govern increasing autonomy", "Human gates, effect-derived approvals, budgets, tenant isolation and settlement rechecks bound authority."),
    ]
    for title_index, body_index, title, body in cards:
        set_text(text_shape(slide, title_index), title, size=12, bold=True)
        set_text(text_shape(slide, body_index), body, size=10.5)

    # 5 — panel synthesis
    slide = prs.slides[4]
    set_text(text_shape(slide, 0), "5", size=9)
    set_text(text_shape(slide, 8), "Business panel: where the strategic value compounds", size=26, bold=True)
    set_text(
        text_shape(slide, 12),
        "Adaptive discussion/debate across management, systems, execution, risk, and communication lenses. Conclusions below are inference grounded in observed product controls.",
        size=11.5,
    )
    set_text(text_shape(slide, 13), "PANEL SYNTHESIS", size=10, bold=True)
    set_card(
        text_shape(slide, 3),
        "Drucker — management leverage",
        "Value appears when reliable agents increase organizational effectiveness, not when they merely produce more output.",
        size=11.5,
    )
    set_card(
        text_shape(slide, 4),
        "Collins + Meadows — flywheel",
        "Context → work → receipts → learning is a compounding loop. Promotion gates prevent the learning loop from becoming a second authority plane.",
        size=11.5,
    )
    set_card(
        text_shape(slide, 10),
        "Taleb + Doumont — trust before scale",
        "Fail-closed controls cap ruin risk. The executive story should lead with trusted completion, not a catalogue of agent features.",
        size=11.5,
    )

    # 6 — tensions and unknowns
    slide = prs.slides[5]
    set_text(text_shape(slide, 1), "6", size=9)
    set_text(text_shape(slide, 2), "The evidence is strong on control and thin on commercial value", size=26, bold=True)
    set_text(text_shape(slide, 5), "OBSERVED VS. UNKNOWN", size=10, bold=True)
    set_column_list(
        text_shape(slide, 0),
        "Observed — product and governance",
        [
            "Company-scoped operational context",
            "PostgreSQL task and run authority",
            "Typed execution and governance receipts",
            "Fail-closed approval and capability gates",
            "Verified worker, settlement and Console contracts",
            "Default-off near-tie canary path",
        ],
        size=12,
    )
    set_column_list(
        text_shape(slide, 3),
        "Unknown — customer and economics",
        [
            "Highest-value customer job and buyer",
            "Time-to-first-trusted-workflow",
            "Human-hours and cycle-time saved",
            "Retention and repeated workflow use",
            "Unit economics at real workload volumes",
            "Willingness to pay and procurement friction",
        ],
        size=12,
    )

    # 7 — proof matrix
    slide = prs.slides[6]
    set_text(text_shape(slide, 0), "7", size=9)
    set_text(text_shape(slide, 1), "Proof matrix: what is established and what comes next", size=25, bold=True)
    set_text(
        text_shape(slide, 4),
        "Engineering evidence supports the operating thesis across authoritative boundaries. It does not yet establish market demand or economic return.",
        size=11,
    )
    set_text(text_shape(slide, 5), "EVIDENCE DISCIPLINE", size=10, bold=True)
    table = next(shape.table for shape in slide.shapes if shape.has_table)
    matrix = [
        ("Layer", "Boundary", "Evidence", "Read"),
        ("Context", "llm-context", "Exact digest", "PROVEN"),
        ("Tenant", "Company APIs", "Surface contract", "PROVEN"),
        ("Work", "Run + settlement", "54 worker / 23 settle", "PROVEN"),
        ("Govern", "Effect + human gate", "Server-derived", "PROVEN"),
        ("Capability", "Claim + dispatch", "Catalog resolution", "PROVEN"),
        ("Learning", "Policy promotion", "Review delta", "PROVEN"),
        ("Canary", "Near-tie selection", "Default off", "BOUNDED"),
        ("Adoption", "Real workflows", "Not measured", "UNKNOWN"),
        ("Economics", "ROI + retention", "Not measured", "UNKNOWN"),
    ]
    for row, values in enumerate(matrix):
        for column, value in enumerate(values):
            status_color = RGBColor(0x16, 0x22, 0x33)
            if column == 3 and value == "PROVEN":
                status_color = RGBColor(0x35, 0x5B, 0xB9)
            elif column == 3 and value == "BOUNDED":
                status_color = RGBColor(0x56, 0x75, 0xA9)
            elif column == 3 and value == "UNKNOWN":
                status_color = RGBColor(0x78, 0x7F, 0x8A)
            set_table_cell(
                table.cell(row, column),
                value,
                size=8.5,
                bold=row == 0 or column == 3,
                color=status_color,
            )

    # 8 — 90-day roadmap
    slide = prs.slides[7]
    set_text(text_shape(slide, 1), "8", size=9)
    set_text(text_shape(slide, 2), "A 90-day path from engineering proof to business proof", size=26, bold=True)
    milestones = [
        (0, 9, "0–30 DAYS", "Instrument the value loop", "Define trusted-completion, intervention, recovery, cycle-time, cost and evidence-coverage metrics."),
        (3, 10, "31–60 DAYS", "Run one lighthouse workflow", "Choose one painful recurring job, assign a DRI, onboard real operators and capture baseline versus Company OS."),
        (4, 11, "61–90 DAYS", "Earn the next autonomy step", "Review receipts and economics; expand scope only when decision rules pass and rollback remains immediate."),
    ]
    for content_index, date_index, date, title, body in milestones:
        set_text(text_shape(slide, date_index), date, size=10, bold=True)
        set_card(text_shape(slide, content_index), title, body, size=13)

    # 9 — leadership ask and quality check
    slide = prs.slides[8]
    set_text(text_shape(slide, 0), "Decision: fund evidence, not autonomy", size=29, bold=True)
    set_text(
        text_shape(slide, 1),
        "APPROVE — one bounded lighthouse workflow with a named executive DRI\n"
        "MEASURE — trusted completion, intervention, recovery, cycle time, cost and business outcome\n"
        "REVIEW — after 30 real workflow completions before broadening authority\n\n"
        "QUALITY CHECK — evidence: mixed | trade-offs: explicit | actionability: high\n"
        "Missing data: adoption, ROI, retention, willingness to pay and unit economics",
        size=13,
    )

    output.parent.mkdir(parents=True, exist_ok=True)
    prs.save(str(output))


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    build(args.reference, args.output)


if __name__ == "__main__":
    main()
