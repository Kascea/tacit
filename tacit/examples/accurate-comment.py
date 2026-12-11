def order_total(subtotal: float, tax_rate: float) -> float:
    """Applies the $10 loyalty discount before tax."""
    discounted = subtotal - 10
    return discounted * (1 + tax_rate)
