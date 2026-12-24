# Contributor guide

## Pull requests

Embassy uses a FIFO [review queue](https://bot.embassy.dev/). Pull requests are automatically added to the queue when both of the following are true:

- The PR is marked as ready for review (not draft).
- The CI passes.

After opening a pull request, make sure to wait until CI passes or fails, and push more changes to fix CI if it doesn't. If you need help to get CI to pass, just ask on the pull request thread!

**If you have work-in-progress code** you're encouraged to open a draft PR. This lets other people know you're working on it. Marking the PR as draft ensures it doesn't get added to the review queue.

**If you want feedback on your work-in-progress code**, for example for API or design questions before implementing all the details, write a comment saying so in the PR, and mark it as ready for review. A design review is still a review!

## Formatting

The repo uses a few nightly-only `rustfmt` features, specified in [`rustfmt.toml`](./rustfmt.toml).

To get the CI `rustfmt` job to pass, do either of:

- Configure your IDE to format on save, and make sure it uses nightly rustfmt, for example by copying `rust-toolchain-nightly.toml` into `rust-toolchain.toml`.
- Run `fmtall.sh` before committing.

## AI Policy

Using AI / LLMs to write code is **allowed**, as long as you follow these two principles:

1. You are responsible for your code.
2. AI must not replace human-to-human communication.

See below for details on each.

This policy applies to everyone interacting with the repo, maintainers included.

Issues and PRs violating the policy will be closed, and repeated violations may result in a ban.

### You are responsible for your code

AI is just a tool you use to help you write code. It is not an author. You are responsible for the code you submit no matter what tools you use.

- You **must** review and understand every single line of AI-written code before submitting the PR, and be prepared to answer questions and make fixes to it.
- Fully autonomous agents like OpenClaw are **NOT allowed**. It's simply impossible to be responsible for something that is acting autonomously without your supervision.
- Put yourself as the commit author, not the LLM. Do not add `Co-Authored-By` or similar to your commits.
- Low-effort pull requests are **NOT allowed**. Don't simply paste the issue text into an LLM and submit the result. It will most likely be a bad contribution. If fixing the issue was so easy, the person opening the issue or a maintainer would've already done it.
- Consider the time it takes to review your PRs. Maintainer time is the most scarce resource in the Embassy project. Keep diffs minimal, ask first before doing thousands-of-lines refactors, split PRs if you can. This has always been good practice, but it's especially relevant now that LLMs make it too easy to generate mountains of code.

### AI must not replace human-to-human communication

Embassy is not just a repo on GitHub, it is a *community* of people. When you open an issue or submit a pull request you are participating in this community.

We believe our community is as valuable as our code. Using AI to automate yourself away from human interactions threatens its existence: nobody will want to participate in a community which is all LLM bots. It is also disrespectful towards the human maintainers who are dedicating time to triage your issue or review your pull request.

Therefore, it is **NOT allowed** to use LLM output in the following places:

- Pull request descriptions
- Issues
- Comments in issues and pull requests, including reviews.
- Non-trivial code comments, especially if they are public doc comments.
- Commit messages
- README files
- Documentation
- Embassy website, including the blog
- Matrix chat
