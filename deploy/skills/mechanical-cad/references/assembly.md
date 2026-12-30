# Assembly and motion

- Select the active configuration and identify the fixed reference, local axes, and intended freedom of each moving group. Capture affected component transforms and joint limits before editing.
- Use shared layout geometry for coupled interfaces. Keep independent and purchased components self-contained. Resolve linked source documents before edits and check for broken or circular references.
- Ground the intended base. Use rigid, revolute, sliding, or other mates according to actual motion. Reuse instances of identical parts. Check for redundant constraints, unintended freedom, and accidental locking.
- After rebuild, compare placement in the parent assembly, including nested occurrences. Preserve user-set positions unless the requested change affects them. Verify that changing a shared component updates the intended instances.
- Check travel endpoints, the positions nearest each obstacle, and interacting motions; a handful of well-chosen positions beats hundreds of samples. Include cables, connectors, and tool envelopes when relevant. Use SolidCraft's `motion.interference` or `joint.sweep` for continuous checks. Report sampled positions and gaps in coverage otherwise. Restore the starting pose.
- Check at least one feasible assembly sequence and removal of service items. Look for trapped components, inaccessible fasteners, and hardware that must be installed first.
- When requested, derive assembly instructions and exploded views from that sequence. Identify part numbers, quantities, orientations, hardware, and access needs at each step. Use a presentation state or separate view and confirm assembled positions are unchanged.
