public class Orders
{
    /// <summary>Applies the 10% loyalty discount before tax.</summary>
    public decimal OrderTotal(decimal subtotal, decimal taxRate)
    {
        var discounted = subtotal * 0.9m;
        return discounted * (1 + taxRate);
    }
}
