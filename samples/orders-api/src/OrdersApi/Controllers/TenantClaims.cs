using System.Security.Claims;

namespace OrdersApi.Controllers;

public static class TenantClaims
{
    public static Guid TenantId(this ClaimsPrincipal user)
    {
        return Guid.Parse(user.FindFirstValue("tenant")
            ?? throw new InvalidOperationException("The access token has no `tenant` claim."));
    }
}
