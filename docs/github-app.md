# Create the GitHub App

runnerdeck registers runners with a GitHub App. An App is better than a
personal access token: its tokens expire after one hour, and it can do only
what you allow.

## Organization runners

1. Go to **Organization settings → Developer settings → GitHub Apps → New
   GitHub App**.
2. Name: for example `my-pc-runners`. Homepage URL: any URL.
3. Clear **Webhook → Active**.
4. Permissions: **Organization permissions → Self-hosted runners: Read and
   write**. Nothing else.
5. Where can this App be installed: **Only on this account**.
6. Click **Create GitHub App**. Write down the **App ID**.
7. Click **Generate a private key**. Your browser downloads a `.pem` file.
8. Click **Install App** and install it on your organization.

## Repository runners

Use the same steps with **Repository permissions → Administration: Read
and write** instead, and install the App on that repository only.

## Runner group

Create a runner group for runnerdeck (**Organization settings → Actions →
Runner groups**). Allow only private repositories, and turn off
**Allow public repositories**. Enter the group name in runnerdeck.

## Give the key to runnerdeck

In the dashboard: **GitHub & runner → Private key → Choose file**. Or:

```powershell
runnerdeck key import C:\Downloads\my-pc-runners.private-key.pem
```

runnerdeck encrypts the key for your Windows user. Delete the downloaded
`.pem` file after you import it.

## Use the runners in a workflow

```yaml
jobs:
  test:
    runs-on: [self-hosted, my-pc]   # my-pc is your computer label
```
