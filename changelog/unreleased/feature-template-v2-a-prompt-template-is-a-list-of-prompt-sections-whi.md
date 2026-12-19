### Changed

- A prompt template is now a list of prompt sections, which may extend another template. An agent uses one template, and an edit to it, to the template it extends, or to one of their sections reaches the agent.
  Devora's own template is made of the built-in sections, including a new one, "Introduction", which holds the greeting and the agent's intro.
  Existing agents and a profile's template file move to templates when Devora starts, with their instructions unchanged; an agent whose instructions would change keeps them as they are, and Devora tells you.
  Two links can end in the move, and Devora tells you of each: a template file that says where agents' own sections go is copied into two prompt sections when agents have some, and is no longer read; and with a template file, an agent's intro section becomes its own intro.
