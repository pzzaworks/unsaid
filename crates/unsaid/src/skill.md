---
name: unsaid
description: Finds the decisions a request leaves open by asking several coding agents what they would choose, before any code is written. Use when a feature or change leaves consequential behaviour unstated, such as limits, timeouts, failure handling, security, money or data. Skip for small edits and fully specified tasks.
---

# Unsaid

Before you write code for a request that leaves consequential behaviour open:

1. Run `unsaid agents` and pick two that say `installed`. With only one, use it with `-n 2`.
2. Run this in the repository, with the user's request in their own words. It can take a minute or more, and it leaves the repository as it is:

   ```bash
   unsaid plan "<the request>" --agents <agent>,<agent> --brief
   ```

3. Ask the user the questions under "Decide these", and those under "Worded differently" whose answers really differ. Ask them all at once, with the answers as options, and wait for the reply before you write code.
4. State the choices the agents share as assumptions the user can correct. Do not turn them into questions.
5. Drop what the request, the code or the project's own rules already settle.

It reads the last commit, so mention uncommitted work in the request when it matters.

Skip it when the task is small, fully specified or easy to undo, or when the user asked you not to ask.

Never run it from inside an unsaid run, when `UNSAID_RUN` is set: it refuses to start.

<!-- Written by `unsaid init`. Remove it with `unsaid init --remove`. -->
