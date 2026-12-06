export type Command = {
  id: string;
  label: string;
  aliases?: string[];
  shortcut?: string;
  privateTarget?: boolean;
  disabled?: () => string | undefined;
} & ({ run: () => unknown; pick?: never } | { pick: () => Command[]; run?: never });

export function rankCommands(commands: readonly Command[], query: string, recent: readonly string[] = []) {
  const term = query.trim().toLowerCase();
  return commands.flatMap((command) => {
    const recentIndex = recent.indexOf(command.id);
    const score = term ? Math.max(...[command.label, ...(command.aliases ?? [])].map((name) => match(name.toLowerCase(), term)))
      : recentIndex < 0 ? 0 : recent.length - recentIndex;
    if (score < 0) return [];
    const reason = command.disabled?.();
    if (reason && !term) return [];
    return [{ command, reason, score }];
  }).sort((a, b) => Number(Boolean(a.reason)) - Number(Boolean(b.reason)) || b.score - a.score);
}

function match(name: string, term: string) {
  if (name === term) return 4;
  if (name.startsWith(term)) return 3;
  const words = name.split(/\s+/);
  if (term.split(/\s+/).every((word) => words.some((candidate) => candidate.startsWith(word)))) return 2;
  let cursor = 0;
  for (const character of term.replace(/\s+/g, '')) {
    const index = name.indexOf(character, cursor);
    if (index === -1) return -1;
    cursor = index + 1;
  }
  return 1;
}
