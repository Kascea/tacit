def order_total(subtotal: float, tax_rate: float) -> float:
    """Applies the 10% loyalty discount before tax."""
    discounted = subtotal * 0.9
    return discounted * (1 + tax_rate)
