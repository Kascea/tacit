interface Order {
  subtotal: number;
  taxRate: number;
}

// Applies the 10% loyalty discount before tax.
export function orderTotal(order: Order): number {
  const discounted = order.subtotal * 0.9;
  return discounted * (1 + order.taxRate);
}
