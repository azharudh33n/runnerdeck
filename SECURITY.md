# Security

## Report a problem

Do not open a public issue for a security problem. Use **Security →
Report a vulnerability** on the GitHub repository page to send a private
report. We reply within 7 days.

## What runnerdeck protects

- The GitHub App private key is encrypted with Windows DPAPI for the
  current user (`%LOCALAPPDATA%\dev.runnerdeck.app\app-key.dpapi`).
- Installation tokens stay in memory and expire after one hour.
- Job containers get a single-use runner registration. A container cannot
  register more runners.
- The control pipe (`\\.\pipe\runnerdeck-<user>`) rejects remote clients.
  Other Windows users cannot write to it.

## What runnerdeck does not protect

- Code in a workflow job runs on your PC. With privileged job containers
  (the default), that code can take control of the Docker VM. Use the
  runners only for repositories and people you trust.
- Never let public repositories use these runners.
