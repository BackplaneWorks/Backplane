# Assembly and motion

- Before editing, note the active configuration, fixed reference, local axes, intended freedom of each moving group, component transforms and joint limits.
- Coupled interfaces share layout geometry. Independent and purchased components stay self-contained. Resolve linked source documents first; check for broken or circular references.
- Ground the base. Choose rigid, revolute, sliding or other mates by real motion. Reuse instances of identical parts. Check for redundant constraints, unintended freedom and accidental locking.
- After a rebuild, compare placement in the parent assembly, nested occurrences included. Preserve user-set positions unless the change affects them. A changed shared component must update its intended instances.
- Travel: check endpoints, positions nearest each obstacle and interacting motions, with cables, connectors and tool envelopes where relevant. `motion.interference` or `joint.sweep` checks continuously; otherwise report the sampled positions and the gaps. Restore the starting pose.
- Check one feasible assembly sequence and removal of service items: trapped parts, inaccessible fasteners, hardware that must go in first.
- When asked, derive instructions and exploded views from that sequence, with part numbers, quantities, orientations, hardware and access per step. Use a separate view and confirm assembled positions are unchanged.
