import { getStore, teamRules, type Project } from '@/store';

function slug(name: string) {
  return (
    name
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-|-$/g, '') || 'project'
  );
}

function downloadFile(filename: string, content: string, mime: string) {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
}

function sortedPrompts(project: Project) {
  return [...(project.prompts ?? [])].sort((a, b) => b.at - a.at);
}

function toMarkdown(project: Project) {
  const lines = [`# ${project.name}`, '', `Exported ${new Date().toLocaleString()}`, ''];
  const prompts = sortedPrompts(project);
  if (prompts.length === 0) {
    lines.push('_No prompts in this project._', '');
    return lines.join('\n');
  }
  prompts.forEach((pr, i) => {
    lines.push(`## ${i + 1}. ${new Date(pr.at).toLocaleString()}`);
    lines.push('');
    lines.push(`- Source: ${pr.source}`);
    lines.push('');
    lines.push(pr.text);
    lines.push('');
    lines.push('---');
    lines.push('');
  });
  return lines.join('\n');
}

function toText(project: Project) {
  const lines = [`Project: ${project.name}`, `Exported: ${new Date().toLocaleString()}`, ''];
  const prompts = sortedPrompts(project);
  if (prompts.length === 0) {
    lines.push('(No prompts in this project.)');
    return lines.join('\n');
  }
  prompts.forEach((pr, i) => {
    lines.push(`[${i + 1}] ${pr.source} - ${new Date(pr.at).toLocaleString()}`);
    lines.push(pr.text);
    lines.push('');
    lines.push('----------');
    lines.push('');
  });
  return lines.join('\n');
}

export type ExportFormat = 'md' | 'txt';

export async function exportProjectPrompts(project: Project, format: ExportFormat) {
  // The download happens here, in the window, so this is where the team's rule holds.
  if ((await teamRules()).deny.includes('exportPrompts')) {
    throw new Error(
      'Your team has turned off exporting prompts. Ask your team owner if you need it.'
    );
  }
  let source = project;
  if (!project.prompts?.length) {
    const store = await getStore(project.id);
    const full = store.projects.find(p => p.id === project.id);
    if (full?.prompts) source = { ...project, prompts: full.prompts };
  }
  const base = `openprompt-${slug(project.name)}-prompts`;
  if (format === 'md') {
    downloadFile(`${base}.md`, toMarkdown(source), 'text/markdown;charset=utf-8');
  } else {
    downloadFile(`${base}.txt`, toText(source), 'text/plain;charset=utf-8');
  }
}
