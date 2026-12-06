export class RowWindow<Row> {
  first = $state(0);
  top = 0;
  before = $state(0);
  after = $state(0);
  private last = $state(0);
  private pages = $state.raw(new Map<number, Row[]>());
  private pending = new Set<number>();
  private generation = 0;
  private from = 0;
  private to = -1;

  constructor(private size: number, readonly height: number) {}

  get rows() {
    return Array.from({ length: this.last - this.first }, (_, i) => {
      const index = this.first + i;
      return this.pages.get(index - index % this.size)?.[index % this.size];
    });
  }

  reset(offset = 0, rows: Row[] = [], total = 0) {
    this.generation++;
    this.pending.clear();
    this.pages = new Map([[offset, rows]]);
    this.first = this.last = offset;
    this.top = offset;
    this.before = 0;
    this.after = Math.min(8_000_000, total * this.height);
  }

  // Keep the scrollbar within a dependable layout height even for very wide arrays.
  private scale(total: number, viewport: number) {
    return Math.max(1, (total * this.height - viewport) / Math.max(1, 8_000_000 - viewport));
  }

  seek(element: HTMLElement, index: number, total: number) {
    element.scrollTop = index * this.height / this.scale(total, element.clientHeight);
  }

  update(element: HTMLElement, total: number, read: (offset: number) => Promise<Row[]>, fail: (error: unknown) => void) {
    const { clientHeight } = element;
    const scrollTop = Math.max(0, element.scrollTop);
    const logical = scrollTop * this.scale(total, clientHeight);
    this.top = Math.max(0, Math.min(total - 1, Math.floor(logical / this.height)));
    this.first = Math.max(0, this.top - 6);
    this.last = Math.min(total, Math.ceil((logical + clientHeight) / this.height) + 6);
    this.before = Math.max(0, scrollTop + this.first * this.height - logical);
    this.after = Math.max(0, Math.min(8_000_000, total * this.height) - this.before - (this.last - this.first) * this.height);
    this.from = Math.max(0, this.first - this.first % this.size - this.size);
    this.to = Math.min(total - 1, this.last + this.size - 1);
    const kept = new Map([...this.pages].filter(([offset]) => offset >= this.from && offset <= this.to));
    if (kept.size !== this.pages.size) this.pages = kept;
    const generation = this.generation;
    for (let offset = this.from; offset <= this.to; offset += this.size) {
      if (this.pages.has(offset) || this.pending.has(offset)) continue;
      this.pending.add(offset);
      void read(offset).then((rows) => {
        if (generation === this.generation && offset >= this.from && offset <= this.to) {
          this.pages = new Map(this.pages).set(offset, rows);
        }
      }, (error: unknown) => {
        if (generation === this.generation && offset >= this.from && offset <= this.to) fail(error);
      }).finally(() => {
        if (generation === this.generation) this.pending.delete(offset);
      });
    }
  }
}
