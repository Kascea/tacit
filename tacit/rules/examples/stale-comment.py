def order_total(subtotal: float, tax_rate: float) -> float:
    """Applies the 10% loyalty discount before tax."""
    taxed = subtotal * (1 + tax_rate)
    return taxed * 0.9
