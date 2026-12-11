public class Orders
{
    /// <summary>Applies the 10% loyalty discount before tax.</summary>
    public decimal OrderTotal(decimal subtotal, decimal taxRate)
    {
        var taxed = subtotal * (1 + taxRate);
        return taxed * 0.9m;
    }
}
