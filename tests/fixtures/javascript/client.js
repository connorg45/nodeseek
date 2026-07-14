// Fixture: console.log calls of several arities, plus a catch clause.

const ENDPOINT = "/api/items";

export async function fetchItems(query) {
  console.log("fetching", query);
  try {
    const response = await fetch(`${ENDPOINT}?q=${query}`);
    if (!response.ok) {
      console.log("bad status", response.status);
      return [];
    }
    return await response.json();
  } catch (err) {
    console.log(err);
    return [];
  }
}

export function summarize(items) {
  console.log();
  return items.reduce((total, item) => total + item.value, 0);
}
