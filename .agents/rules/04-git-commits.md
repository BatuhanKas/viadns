---
description: Frequent, small, atomic git commit workflow
---

# Git Commit Hygiene

- Commit frequently: prefer many small, logical, atomic commits over large monolithic commits.
- Each commit should represent one cohesive change that builds cleanly on its own.
- Write clear, concise commit messages in English (e.g., `feat: add TTL decrement to DNS cache`, `chore: configure rustfmt and gitignore`).
- Never commit build artifacts, secrets, or local temporary files.
