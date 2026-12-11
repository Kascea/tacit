interface Order {
  subtotal: number;
  taxRate: number;
}

// Applies the 10% loyalty discount before tax.
export function orderTotal(order: Order): number {
  const taxed = order.subtotal * (1 + order.taxRate);
  return taxed * 0.9;
}
