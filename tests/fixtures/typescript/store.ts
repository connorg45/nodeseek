// Fixture: non-null assertions and typed calls.

interface Item {
  id: string;
  value: number;
}

export class Store {
  private items = new Map<string, Item>();

  add(item: Item): void {
    this.items.set(item.id, item);
  }

  get(id: string): Item {
    // Two non-null assertions in this file, which `$X!` matches.
    return this.items.get(id)!;
  }

  first(ids: string[]): Item {
    return this.items.get(ids[0])!;
  }

  total(): number {
    let sum = 0;
    for (const item of this.items.values()) {
      sum += item.value;
    }
    return sum;
  }
}
