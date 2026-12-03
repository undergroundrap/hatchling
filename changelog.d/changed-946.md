- **When a site is refused or still waiting for the owner, the agent is told what to do next** (part of [#946](https://github.com/undergroundrap/hatchling/issues/946)). A site waiting for the owner told the agent to fetch or open it "again later", which invited the same call straight away. A site the owner didn't decide on in time told it to ask again, and a refusal by the owner or the operator said only that. Now each says the next step:
  - **Waiting for the owner:** don't ask again now. Do the rest of the task without it, ask once more only if the task still needs it, and say in the answer if it's still waiting.
  - **Not decided in time:** don't try it again in this run. Carry on without it, and say the owner didn't decide ([#972](https://github.com/undergroundrap/hatchling/issues/972)).
  - **Refused by the owner or the operator:** don't try it again. Carry on without it, and say it was refused. A site the operator refuses is said to be this install's setting, which the owner can't allow from the app: "the operator" alone was read by a small model as the site's operator, or as a site not yet allowed.
  - **Couldn't be put to the owner:** don't try it again in this run, and say it needs the owner's yes.

  The browser's words fit a step on a page as well as a site, since the owner is asked about both.
