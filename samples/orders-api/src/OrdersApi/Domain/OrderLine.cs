namespace OrdersApi.Domain;

public class OrderLine
{
    public int Id { get; init; }
    public required string Sku { get; init; }
    public required int Quantity { get; init; }
    public required decimal UnitPrice { get; init; }
}
