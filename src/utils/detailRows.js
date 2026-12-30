/** 只记录实际测量值与预估行高的差。树状数组按需扩容，尾部增长无需重建历史位置。 */
export function createRowLayout(estimate) {
  const heights = new Map();
  const tree = new Map();
  let capacity = 1;

  const measure = (index, height) => {
    if (!(height > 0)) return false;
    const diff = height - (heights.get(index) ?? estimate);
    if (!diff) return false;
    heights.set(index, height);
    while (capacity <= index) {
      tree.set(capacity * 2, tree.get(capacity) || 0);
      capacity *= 2;
    }
    for (let i = index + 1; i <= capacity; i += i & -i) {
      tree.set(i, (tree.get(i) || 0) + diff);
    }
    return true;
  };

  const top = index => {
    let offset = index * estimate;
    for (let i = Math.min(index, capacity); i > 0; i -= i & -i) offset += tree.get(i) || 0;
    return offset;
  };

  function locate(count, y) {
    if (!heights.size) return Math.min(count, Math.max(0, Math.floor(y / estimate)));
    let lo = 0;
    let hi = count;
    while (lo < hi) {
      const mid = Math.floor((lo + hi + 1) / 2);
      if (top(mid) > y) hi = mid - 1;
      else lo = mid;
    }
    return lo;
  }

  function range(count, scroll, height) {
    const start = Math.max(0, locate(count, scroll) - 4);
    const end = Math.min(count, locate(count, scroll + height) + 5);
    return { start, length: end - start, before: top(start), after: top(count) - top(end) };
  }
  return { measure, top, locate, range };
}
