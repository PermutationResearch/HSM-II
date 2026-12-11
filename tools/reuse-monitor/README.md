# Public code reuse monitoring

Scan tracked, production-like source files at a committed revision against GitHub's public code search. Install and authenticate GitHub CLI, then run:

```sh
python3 tools/reuse-monitor/scan.py --output outputs/reuse-monitor/scan.json
python3 tools/reuse-monitor/scan.py --output outputs/reuse-monitor/scan.json --resume
```

Each invocation attempts at most 10 files by default; set `--max-files N` to change this. The report is checkpointed after each file and can be resumed at the same commit and excluded repository. Pass `--ref` to select a commit, `--file` repeatedly to scan chosen files, and `--exclude-repo owner/name` to change the original-repository exclusion. The scanner uses committed content, not unstaged edits.

The automatic inventory filters known test, vendor, generated, documentation, and dependency directories, test/spec filenames, and supported source extensions. It excludes Rust code following a `#[cfg(test)]` marker and skips candidate lines containing test/assert markers. These are heuristics: review `skipped`, excluded scope and provenance. Test code embedded in production files and third-party code outside excluded paths may still be selected. Files with unclear provenance, no usable passage, or unsupported types are not scanned and prevent a complete report.

Up to three identifiers from one three-line passage are selected per file and sent to GitHub search; candidate public blobs are fetched and verified against the passage after whitespace normalization. The report includes the source commit, source and matching excerpts, hashes, URLs, skipped files, outstanding files, and errors. Search results are paginated, but verification stops after 50 public candidates per passage so a common query cannot stall the run. The report marks searches incomplete when this limit or GitHub's 1,000-result ceiling is exceeded, or when GitHub reports incomplete results. Requiring multiple identifiers can miss copies that retain a passage in a form GitHub indexes differently. A search or blob failure is not evidence of absence. This tool does not detect private analysis, unindexed copies, code that does not retain the selected identifier, or substantially changed code. A match is a lead for human review, not proof of copying or infringement.

Reports contain source excerpts; store them appropriately. Search sends identifiers to GitHub: review confidentiality and the repository's license before running. The root license rider names GitHub and Microsoft as restricted parties; seek legal advice on its effect on GitHub use.
