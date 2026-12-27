// SPDX-License-Identifier: Apache-2.0
// Known-bad control for tools/check-ui-kit.mjs: every rule must trip on this file.
export function Bad() {
  const price = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).format(29);
  return (
    <div class="ml-4 pr-2 text-left bg-[#ff0000] !p-2" style={{ color: "red", "--ok": "1" }}>
      <span style="margin-left: 4px">$29 per hour {price}</span>
      <button type="button">Add to cart</button>
      <p>Managed Agents by Sample Agency</p>
      <input name="price_minor" />
      <MoneyInput label="Team rate" />
    </div>
  );
}
