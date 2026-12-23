---
name: unsaid
description: Use BEFORE writing code whenever a request adds or changes behaviour and leaves a value or rule open that you would otherwise pick yourself, such as how many retries, which timeout, what happens on failure, who may do it, or how money and data are handled. Shows which of those choices other coding agents would make differently, so you can ask the user first. Skip for small edits and fully specified tasks.
---

# Unsaid

Before you write code for a request that leaves consequential behaviour open:

1. Run `unsaid agents` and pick two that say `installed`. With only one, use it with `-n 2`. An agent that is not signed in is left out, and the other is asked twice.
2. Run this in the repository, with the user's request in their own words. It can take a minute or more, and it leaves the repository as it is:

   ```bash
   unsaid plan "<the request>" --agents <agent>,<agent> --brief
   ```

3. Ask the user the questions under "Decide these", and those under "Worded differently" whose answers really differ. Ask them all at once, with the answers as options, and wait for the reply before you write code.
4. State the choices the agents share as assumptions the user can correct. Do not turn them into questions.
5. Drop what the request, the code or the project's own rules already settle.

It reads the last commit, so mention uncommitted work in the request when it matters.

Skip it when the task is small, fully specified or easy to undo, or when the user asked you not to ask.

When the work is done and it left you to decide something, run `unsaid review` and name what it lists under "Decided, and never mentioned to you" in your closing message. When the user settles one, keep it with `unsaid settle "max retries = 5"`.

Never run it from inside an unsaid run, when `UNSAID_RUN` is set: it refuses to start.

<!-- Written by `unsaid init`. Remove it with `unsaid init --remove`. -->
