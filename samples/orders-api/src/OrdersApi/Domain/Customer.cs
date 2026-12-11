namespace OrdersApi.Domain;

public enum CustomerTier { Standard, Silver, Gold }

public class Customer
{
    public Guid Id { get; init; } = Guid.NewGuid();
    public required Guid TenantId { get; init; }
    public required string Name { get; set; }
    public required string Email { get; set; }
    public CustomerTier Tier { get; set; } = CustomerTier.Standard;
}
