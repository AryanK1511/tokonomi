# Promote tested executables without rebuilding

An RC and its stable release need different labels even though users tested the exact executable we want to ship. Embed the target version and commit in each **Tokonomi Build** and keep the release label in authenticated metadata alongside it. This preserves the Agent's crate version on the wire and lets promotion change packaging without changing executable bytes.

## Considered Options

- Embedding the RC label would leave it visible after promotion or require a second compilation that users never tested.
- Inferring the label from the commit alone cannot distinguish two releases of the same build offline.
