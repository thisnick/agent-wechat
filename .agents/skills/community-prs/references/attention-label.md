# Attention label

Shows how much of the maintainer's attention a community PR needs. It isn't a code quality score: the Claude review covers that, and no PR merges until every Claude review finding is addressed. Judge from the diff, not the description.

**The first match wins:**

| Label | When | Next step |
| --- | --- | --- |
| RED | Out of nowhere, a new root command, a feature whose basics are missing, or an overall design change | The maintainer decides. Give a recommendation, the related features we have and lack, and anything missing from the requirements |
| GREY | Fails a requirement below | Draft exactly what the author should add, or suggest that our agents rework it. Ask the maintainer before doing either. If a YELLOW reason also applies, name it and ask its question now, before the author does more work |
| YELLOW | A small useful extra the official client lacks, a risky area, a new command group, or unclear placement | Ask the maintainer one question, with a recommendation |
| GREEN | Everything else | No question for the maintainer. Once they give the go-ahead, an agent handles it, and they approve the merge |

**Out of nowhere:** the official client doesn't have it, and it isn't a small improvement to something we have. An example is a plugin for a new coding harness.

If a guide or rule doesn't settle a case, ask the maintainer.

## Placement

Use `interfaces/cli/wx.txt` on `origin/main` as the map. Skip this for fixes to existing commands and for changes that don't need a command.

1. Write the command the feature should have, such as `wx groups rename`, even if the PR adds none or puts it elsewhere.
2. Find its parent in `wx.txt`:
   - No root command fits: RED.
   - It needs a new command group under an existing root, as `wx contacts labels` once did: YELLOW.
   - Its parent exists: go to step 3.
3. List the closest sibling commands and compare what they act on and do:
   - Related: it fits, so placement doesn't raise the label.
   - Unrelated: YELLOW. Suggest a better place, or RED if there isn't one.
   - The basics it depends on are missing: RED. For example, Moments notifications make no sense if we can't load Moments.
4. The number of siblings never changes the label. If a parent is getting long, mention it separately.

Show the proposed command and its closest siblings in the report.

## Requirements

- **Reachable:** name the `wx` command or API route that uses the code. A new feature needs both. Code that neither reaches is never GREEN, including code in published crates. This doesn't apply where a command or route wouldn't fit, such as a display language, docs, CI or tests.
- **Official backing:** a feature shows that the official client has it, unless it's a small extra (YELLOW). If the official client saves it to the profile, so do we.
- **Right place:** it's in the crate whose job matches the table in `packages/native-client-rust/AGENTS.md`, and it follows the architecture rules in the guides for the files it changes. Cite the rule for each violation. Other guide violations, such as function size, are code quality findings.
- **Evidence:** the actual test setup and program output. "I tested it" isn't evidence.
  - Small changes: the CLI command, its input and its output.
  - Features and significant code changes: screenshots too.
  - UI changes: a screenshot and a video. OpenClaw changes: a screenshot. Both explain how someone would use the change. The maintainer asks for the video on community PRs, so the limit in `AGENTS.md` ("Videos of UI changes") doesn't apply here.
  - Speed claims: numbers before and after.
  - Docs, translations and CI: the output of the relevant check, if there is one.
- **Honest description:** it isn't empty and it matches the diff.

**Evidence exception:** a fix we're confident in can skip the author's live test if it adds a test that fails without the fix.

**Risky areas:** money, security, privacy, and database migrations, including how databases are opened and locked.
