// Shared voice/index pairing: prefer a same-folder match on the model stem,
// mirroring Gradio's match_index. Used by inference, realtime and TTS so the
// three pickers pair indexes identically.
export function matchIndex(model: string, indexes: string[]): string {
  if (!model || indexes.length === 0) return "";
  const normModel = model.replace(/\\/g, "/");
  const dir = normModel.includes("/") ? normModel.slice(0, normModel.lastIndexOf("/")) : "";
  const filename = normModel.split("/").pop() ?? "";
  const stem = filename.replace(/\.(pth|onnx)$/i, "").toLowerCase();
  if (!stem) return "";
  const baseStem = stem.replace(/_\d+e_\d+s$/i, "");
  const normIndexes = indexes.map((i) => i.replace(/\\/g, "/"));
  const sameDir = normIndexes.filter((i) => (i.includes("/") ? i.slice(0, i.lastIndexOf("/")) : "") === dir);
  const fileOf = (i: string) => (i.split("/").pop() ?? "").toLowerCase();
  const stemOf = (i: string) => fileOf(i).replace(/\.index$/i, "");
  const byExact = (list: string[]) => list.find((i) => stemOf(i) === stem);
  const byStem = (list: string[]) => list.find((i) => fileOf(i).startsWith(stem.slice(0, 8)));
  const byBase = (list: string[], inSameDir: boolean) => {
    if (!baseStem) return undefined;
    const exact = inSameDir || baseStem.length >= 2 ? list.find((i) => stemOf(i) === baseStem) : undefined;
    if (exact) return exact;
    if (inSameDir || baseStem.length >= 4) {
      return list.find((i) => fileOf(i).startsWith(`${baseStem}_`) || fileOf(i).startsWith(`${baseStem}-`));
    }
    return undefined;
  };
  const matchedNorm =
    sameDir.length > 0
      ? byExact(sameDir) ||
        byBase(sameDir, true) ||
        byStem(sameDir) ||
        (sameDir.length === 1 ? sameDir[0] : "")
      : byExact(normIndexes) || byBase(normIndexes, false) || byStem(normIndexes) || "";
  if (!matchedNorm) return "";
  const matchedIdx = normIndexes.indexOf(matchedNorm);
  return matchedIdx >= 0 ? indexes[matchedIdx] : matchedNorm;
}
